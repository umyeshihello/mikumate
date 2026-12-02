# vrm

A renderer-agnostic Rust port of [@pixiv/three-vrm](https://github.com/pixiv/three-vrm)
and [@pixiv/three-vrm-animation](https://github.com/pixiv/three-vrm/tree/dev/packages/three-vrm-animation).
three.js is replaced by a small glTF reader (`gltf`) and an arena scene graph (`scene`);
each three-vrm package maps to one module:

- three-vrm-core: `humanoid`, `expressions`, `look_at`, `FirstPerson`, `Meta`
- three-vrm-materials-mtoon / hdr-emissive-multiplier: `material`
- three-vrm-materials-v0compat: `v0compat`
- three-vrm-springbone: `spring_bone`
- three-vrm-node-constraint: `constraint`
- three-vrm-animation: `animation` (`load_vrma`, `Clip` = `createVRMAnimationClip`, `Mixer`)

```rust
let mut vrm = vrm::Vrm::load(&std::fs::read("model.vrm")?)?;
vrm.rotate_vrm0();
let anim = vrm::load_vrma(&std::fs::read("wave.vrma")?)?.remove(0);
let mut mixer = vrm::Mixer { clips: vec![vrm::Clip::new(&anim, &vrm)], actions: vec![] };
mixer.play(0, true, 0.0);
// every frame
mixer.advance(dt);
mixer.apply(&mut vrm);
vrm.update(dt);
vrm.model.scene.update_world(); // then draw vrm.model
```

## Parity with upstream

`parity/` runs the real three-vrm in Node and `examples/parity.rs` runs this crate on the
same model and clips; `compare.py` reports the largest world-position difference of
every humanoid and spring bone:

```sh
(cd crates/vrm/parity && npm i && node ref.mjs model.vrm ref.json clip.vrma...)
cargo run -p vrm --release --example parity -- model.vrm rs.json clip.vrma...
python3 crates/vrm/parity/compare.py ref.json rs.json
```
