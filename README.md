# MikuMate

A free Desktop Mate-style desktop mascot for any VRM model, written in Rust
(Bevy + [`bevy_vrm1`](https://github.com/not-elm/bevy_vrm1)). Windows and macOS (universal).

Version 2.x is a rewrite of the 1.x Electron app with the same features and the same settings
location; 1.x lives in git history (tag `v1.0.1`). The end-user guide is `packaging/README.txt`
(shipped inside every release zip).

## Layout

| Path | What |
| --- | --- |
| `src/vrm0.rs` | VRM 0.x → 1.0 converter on raw GLB bytes (`bevy_vrm1` only reads 1.0). Ports `three-vrm`'s 0.x import semantics. |
| `src/mascot.rs` | Model loading, behaviour state machine, expressions, gaze, mouse interaction |
| `src/hit.rs` | Pixel-exact click-through hit test (64×64 readback camera under the cursor) |
| `src/platform.rs` | Work area, global cursor, overlay window tweaks (Win32 / AppKit / X11 for dev) |
| `src/menu.rs` | Native context + tray menu (`muda`, `tray-icon`), file dialog (`rfd`) |
| `src/voice.rs` | Voice lines (`rodio`) with RMS-envelope lip sync |
| `src/ui.rs` | Speech bubble and no-model hint |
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

Headless self-test (one screenshot per state, plus a click-through hit-test check in the log):

```sh
MIKU_MODEL=/path/model.vrm MIKU_TEST=/tmp/out xvfb-run -a -s "-screen 0 1600x900x24" cargo run --release
```

## CI/CD

`.github/workflows/build.yml`: every push/PR runs rustfmt, pedantic clippy (`-D warnings`) and
tests on Linux, and builds Windows x64 and macOS universal (arm64 + x86_64, ad-hoc signed) in
parallel on native runners with cached dependencies. Linting is only in the lint job (pedantic clippy runs on Linux, Windows and macOS there,
since the Win32/AppKit code only compiles there). Pushing a tag `vX.Y.Z` that matches
`Cargo.toml` publishes a release with both zips, `SHA256SUMS.txt`, and build provenance
attestations once both builds finish.

```sh
gh attestation verify MikuMate-2.0.0-windows-x64.zip --repo umyeshihello/mikumate
```
