# MikuMate

A free Desktop Mate-style desktop mascot for any VRM model, written in Rust on `winit` +
`wgpu`, with VRM support from `crates/vrm` (a port of `@pixiv/three-vrm` and
`three-vrm-animation`). Windows and macOS (universal).

Version 2.x replaced the 1.x Electron app with the same features and the same settings
location; 1.x lives in git history (tag `v1.0.1`). The end-user guide is `packaging/README.txt`
(shipped inside every release zip).

## Layout

| Path | What |
| --- | --- |
| `crates/vrm` | VRM 0.x/1.0 + VRMA loading and runtime (humanoid, expressions, look-at, spring bones, constraints, MToon parameters); see its README |
| `src/main.rs` | Window and event loop (`winit`), logging, crash log |
| `src/app.rs` | App state and the per-frame update, in a fixed order |
| `src/render.rs`, `src/shaders/` | `wgpu` renderer: GPU skinning, morph targets, MToon + outlines, overlays, hit-test patch, screenshots |
| `src/character.rs` | Background model loading, clips, head turn, expressions, two-bone arm IK |
| `src/mascot.rs` | Behaviour: a port of Desktop Mate's state machine (stand, sit on windows/taskbars, drag with snapping, gravity, picked, head pats, hop between windows, hide at screen edges, jump in/out) and mouse interaction |
| `src/apps.rs` | Other apps' windows (front to back, maximized, last activated) as platforms to sit on |
| `src/hit.rs` | Pixel-exact click-through hit test (64×64 patch under the cursor, read back asynchronously) |
| `src/ragdoll.rs` | Middle-click ragdoll: Verlet joints, display "rooms" as walls/floors/ceilings |
| `src/desktop.rs` | Multi-display: all displays in one desktop space; a single overlay window follows her across them |
| `src/platform.rs` | Displays + work areas, other apps' windows + the active one, global cursor, moving/tweaking the window (Win32 / AppKit + CoreGraphics / X11 for dev) |
| `src/menu.rs` | Native context + tray menu (`muda`, `tray-icon`), file dialog (`rfd`) |
| `src/voice.rs` | Voice lines (`rodio`) with RMS-envelope lip sync |
| `src/ui.rs` | Speech bubble and no-model hint (`tiny-skia`, `ab_glyph`) |
| `src/selftest.rs` | Scripted self-test with screenshots |
| `assets/` | Bundled into the binary: 15 `.vrma` clips, icon, font |
| `packaging/` | `Info.plist`, user README shipped in the zips |

## Develop

```sh
cargo run                                  # put a .vrm in ./models or pick one on first launch
cargo clippy --all-targets -- -D warnings  # clippy::pedantic is enabled in Cargo.toml
cargo test
```

Linux needs `libasound2-dev libudev-dev libwayland-dev libxkbcommon-dev libx11-dev`. Linux is a
development target only (no tray menu); releases are Windows and macOS.

Headless self-test (one screenshot per state, plus a click-through hit-test check in the log; app
windows are injected, since X11 window tracking is not implemented):

```sh
MIKU_MODEL=/path/model.vrm MIKU_TEST=/tmp/out xvfb-run -a -s "-screen 0 1600x900x24" cargo run --release
# two displays (Xvfb cannot split RandR monitors, so fake the layout; adds a drag-across step):
MIKU_DISPLAYS=1600x900+0+0,1600x700+1600+100 MIKU_MODEL=... MIKU_TEST=... xvfb-run -a -s "-screen 0 3200x900x24" cargo run --release
```

## CI/CD

`.github/workflows/build.yml`: every push/PR builds Windows x64 and macOS universal (arm64 +
x86_64, ad-hoc signed) in parallel on native runners with cached dependencies. Pushing a tag
`vX.Y.Z` that matches `Cargo.toml` publishes a release with both zips and `SHA256SUMS.txt` once
both builds finish. CI does not lint; run `cargo fmt`, `cargo clippy --all-targets -- -D warnings`
(pedantic) and `cargo test` locally. (GitHub artifact attestations are not available for
user-owned private repositories, so releases are verified by checksum.)
