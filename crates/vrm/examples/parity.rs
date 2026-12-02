//! Dump world positions of humanoid and spring bones while playing .vrma clips, in the
//! same format as the three-vrm reference script, for parity checks.
//! Usage: cargo run -p vrm --release --example parity -- model.vrm out.json clip.vrma...

use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use vrm::{Clip, Mixer, Vrm, load_vrma};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let frames: Vec<usize> =
        std::env::var("FRAMES").unwrap_or_else(|_| "1,30,60,120,240".into()).split(',').map(|x| x.parse().unwrap()).collect();
    let bytes = std::fs::read(&args[0])?;
    let mut clips = Map::new();
    let mut ids = Vec::new();
    let mut humanoid: Vec<usize> = Vec::new();
    for path in &args[2..] {
        let mut v = Vrm::load(&bytes)?;
        v.rotate_vrm0();
        humanoid = v.humanoid.raw.bones.values().copied().collect();
        let mut watch: BTreeSet<usize> = humanoid.iter().copied().collect();
        watch.extend(v.spring_bones.iter().flat_map(|s| s.joints.iter().map(|j| j.bone)));
        ids = watch.into_iter().collect();
        let anim = load_vrma(&std::fs::read(path)?)?.remove(0);
        let mut mixer = Mixer { clips: vec![Clip::new(&anim, &v)], actions: vec![] };
        mixer.play(0, true, 0.0);
        let mut rec = Map::new();
        for f in 1..=*frames.last().unwrap() {
            mixer.advance(1.0 / 60.0);
            mixer.apply(&mut v);
            v.update(1.0 / 60.0);
            v.model.scene.update_world();
            if frames.contains(&f) {
                let p: Vec<Value> = ids.iter().map(|&i| json!(v.model.scene.world_position(i).to_array())).collect();
                rec.insert(f.to_string(), Value::Array(p));
            }
        }
        let name = std::path::Path::new(path).file_name().unwrap().to_string_lossy().into_owned();
        clips.insert(name, Value::Object(rec));
    }
    std::fs::write(&args[1], serde_json::to_string(&json!({ "nodes": ids, "humanoid": humanoid, "clips": clips }))?)?;
    Ok(())
}
