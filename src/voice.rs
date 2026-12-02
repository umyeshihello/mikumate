//! Optional voice lines with lip sync.
//!
//! Files in the voice folder are named `<category>_<anything>.(ogg|mp3|wav|m4a)`. Each
//! file is decoded once, an RMS loudness envelope is computed at 60 Hz (matching the
//! Electron build's `WebAudio` analyser), and the envelope drives the `aa` mouth shape
//! while the samples play.

use crate::config::Config;
use crate::mascot::{Mate, Say};
use bevy::prelude::*;
use rodio::Source;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Resource, Default)]
pub struct Voices(pub Vec<(String, PathBuf)>);

/// Audio output lives on the main thread (`cpal` streams are not `Send` everywhere).
#[derive(Default)]
pub struct Audio {
    sink: Option<rodio::MixerDeviceSink>,
    player: Option<rodio::Player>,
    envelope: Vec<f32>,
    started: Option<Instant>,
}

#[must_use]
pub fn list(cfg: &Config) -> Vec<(String, PathBuf)> {
    let Ok(rd) = std::fs::read_dir(cfg.voice_dir()) else { return Vec::new() };
    let mut out: Vec<(String, PathBuf)> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().and_then(|x| x.to_str()).is_some_and(|x| ["ogg", "mp3", "wav", "m4a"].contains(&x.to_ascii_lowercase().as_str()))
        })
        .filter_map(|p| {
            let name = p.file_name()?.to_str()?.to_owned();
            let cat = name.split(['_', '-', '.', ' ']).next()?.to_lowercase();
            Some((cat, p))
        })
        .collect();
    out.sort();
    out
}

fn decode(path: &PathBuf) -> anyhow::Result<(u16, u32, Vec<f32>)> {
    let src = rodio::Decoder::try_from(std::fs::File::open(path)?)?;
    let channels = src.channels().get();
    let rate = src.sample_rate().get();
    Ok((channels, rate, src.collect()))
}

fn envelope(channels: u16, rate: u32, samples: &[f32]) -> Vec<f32> {
    let window = ((rate / 60).max(1) as usize) * usize::from(channels.max(1));
    samples
        .chunks(window)
        .map(|w| {
            #[allow(clippy::cast_precision_loss)]
            let ms = w.iter().map(|x| x * x).sum::<f32>() / w.len() as f32;
            (ms.sqrt() * 8.0).min(1.0)
        })
        .collect()
}

pub fn speak(mut says: MessageReader<Say>, cfg: Res<Config>, voices: Res<Voices>, mut audio: NonSendMut<Audio>) {
    for s in says.read() {
        let pool: Vec<&PathBuf> = voices.0.iter().filter(|(c, _)| *c == s.cat).map(|(_, p)| p).collect();
        if cfg.muted || pool.is_empty() {
            continue;
        }
        let path = crate::mascot::pick(&pool);
        let (channels, rate, samples) = match decode(path) {
            Ok(d) => d,
            Err(e) => {
                warn!("voice failed {}: {e}", path.display());
                continue;
            }
        };
        if audio.sink.is_none() {
            match rodio::DeviceSinkBuilder::open_default_sink() {
                Ok(sink) => audio.sink = Some(sink),
                Err(e) => {
                    warn!("no audio output: {e}");
                    continue;
                }
            }
        }
        let Some(sink) = audio.sink.as_ref() else { continue };
        let player = rodio::Player::connect_new(sink.mixer());
        audio.envelope = envelope(channels, rate, &samples);
        let (Some(ch), Some(sr)) = (std::num::NonZero::new(channels), std::num::NonZero::new(rate)) else { continue };
        player.append(rodio::buffer::SamplesBuffer::new(ch, sr, samples));
        player.play();
        audio.player = Some(player);
        audio.started = Some(Instant::now());
    }
}

pub fn lip_sync(mut mate: ResMut<Mate>, audio: NonSend<Audio>) {
    let level = audio.started.and_then(|t| {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let i = (t.elapsed().as_secs_f32() * 60.0) as usize;
        audio.envelope.get(i).copied()
    });
    match level {
        Some(v) => mate.talk += (v - mate.talk) * 0.5,
        None => mate.talk *= 0.8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_tracks_loudness() {
        let mut s = vec![0.0f32; 4800];
        s.extend(std::iter::repeat_n(0.5f32, 4800));
        let e = envelope(1, 48_000, &s);
        assert_eq!(e.len(), 12);
        assert!(e[0] < 0.01 && (e[11] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn categories_from_file_names() {
        let dir = std::env::temp_dir().join(format!("mikumate-voices-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["click_1.ogg", "greet-hi.mp3", "Idle 2.wav", "notes.txt"] {
            std::fs::write(dir.join(f), b"").unwrap();
        }
        let cfg = Config { voice_dir: Some(dir.clone()), ..Config::default() };
        let cats: Vec<String> = list(&cfg).into_iter().map(|(c, _)| c).collect();
        assert_eq!(cats, ["click", "greet", "idle"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
