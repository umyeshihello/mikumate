//! Load a VRM and optional .vrma clips, play each clip and report what changed.
//! Usage: cargo run -p vrm --release --example inspect -- model.vrm [clip.vrma ...]

use std::time::Instant;
use vrm::{Clip, HumanBone, Mixer, Vrm, load_vrma};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let t = Instant::now();
    let mut v = Vrm::load(&std::fs::read(&args[0])?)?;
    v.rotate_vrm0();
    let m = &v.model;
    println!(
        "{} ({:?}) loaded in {:.0} ms: {} nodes, {} draws, {} materials ({} mtoon outlines), {} images, {} skins",
        v.meta.as_ref().map_or("?", |m| m.name.as_str()),
        v.meta_version,
        t.elapsed().as_secs_f64() * 1e3,
        m.scene.nodes.len(),
        m.draws.len(),
        m.materials.len(),
        m.materials.iter().filter(|x| x.is_outline).count(),
        m.images.len(),
        m.skins.len()
    );
    println!(
        "humanoid bones {}, expressions {:?}, lookAt {}, spring joints {} colliders {}, constraints {}",
        v.humanoid.raw.bones.len(),
        v.expressions.as_ref().map(|e| e.expressions.iter().map(|x| x.name.as_str()).collect::<Vec<_>>()),
        v.look_at.as_ref().map_or("none", |l| match l.applier {
            vrm::look_at::Applier::Bone { .. } => "bone",
            vrm::look_at::Applier::Expression { .. } => "expression",
        }),
        v.spring_bones.as_ref().map_or(0, |s| s.joints.len()),
        v.spring_bones.as_ref().map_or(0, |s| s.colliders.len()),
        v.constraints.as_ref().map_or(0, |c| c.constraints.len()),
    );
    let head = v.humanoid.raw_node(HumanBone::Head).unwrap();
    let hips = v.humanoid.raw_node(HumanBone::Hips).unwrap();
    v.update(0.0);
    println!("rest: head y {:.3}, hips y {:.3}", v.model.scene.world_position(head).y, v.model.scene.world_position(hips).y);
    let mut mixer = Mixer::default();
    for path in &args[1..] {
        let anims = load_vrma(&std::fs::read(path)?)?;
        let a = &anims[0];
        mixer.clips.push(Clip::new(a, &v));
        let c = mixer.clips.last().unwrap().clone();
        mixer.play(mixer.clips.len() - 1, true, 0.0);
        let mut max_d = 0.0f32;
        let rest_head = v.model.scene.world_position(head);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let frames = (c.duration * 60.0).ceil().max(1.0) as usize;
        let t = Instant::now();
        for _ in 0..frames {
            mixer.advance(1.0 / 60.0);
            mixer.apply(&mut v);
            v.update(1.0 / 60.0);
            max_d = max_d.max(v.model.scene.world_position(head).distance(rest_head));
        }
        let per = t.elapsed().as_secs_f64() * 1e6 / frames as f64;
        let name = std::path::Path::new(path).file_name().unwrap().to_string_lossy();
        println!(
            "{name:24} {:5.2}s rot {:2} hips {} expr {} lookAt {} | head moved up to {:.3} m, hips y now {:.3}, {:.0} us/frame",
            c.duration,
            c.rotation.len(),
            c.hips_translation.is_some(),
            c.expressions.len(),
            c.look_at.is_some(),
            max_d,
            v.model.scene.world_position(hips).y,
            per
        );
    }
    Ok(())
}
