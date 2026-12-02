# MikuMate

A free Desktop Mate-style desktop mascot (Electron + three-vrm) for any VRM model.

## Dev

```
npm install
npm start                      # put a .vrm in models/ or pick one on first launch
npm run build:win | build:mac | build:linux
```

macOS builds made on Linux must be ad-hoc signed afterwards: `rcodesign sign build/MikuMate-darwin-<arch>/MikuMate.app`, zipped with `zip -ry`.

Headless self-test (screenshots of every state into a folder):

```
MIKU_MODEL=/path/model.vrm MIKU_TEST=/tmp/out xvfb-run -a -s "-screen 0 1600x900x24" npx electron . --no-sandbox --ignore-gpu-blocklist --use-angle=swiftshader
```

## User guide

```
MikuMate - a free Desktop Mate style desktop mascot for any VRM model
=====================================================================

Windows: unzip, run MikuMate.exe. If SmartScreen warns: More info > Run anyway.
macOS:   unzip, drag MikuMate.app to Applications. First launch: right-click MikuMate.app > Open > Open
         (it is not notarized by Apple). If macOS says it is "damaged", run in Terminal:
           xattr -cr /Applications/MikuMate.app
         Pick MikuMate-mac-arm64 for M1/M2/M3/M4 Macs and MikuMate-mac-x64 for Intel Macs.
         She lives in the menu bar (teal M icon), not the Dock.

First launch asks for a .vrm file. Or drop one into the "models" folder next to MikuMate.exe (Windows) or into ~/Library/Application Support/MikuMate/models (macOS).

Controls
- Hover her: the window becomes clickable only over her body, the rest of the screen stays click-through.
- Click: reaction (wave / happy / bashful / bow). Click 5 times fast: backflip.
- Drag: pick her up. Release: she falls back to the taskbar.
- Double-click: dance.
- Right-click her or the tray icon: menu (dance, sit, bow, size, walk on/off, bubbles, load model, voices, quit).
- She idles, walks along the taskbar, sits on the taskbar edge, dances, follows your cursor with eyes and head, blinks.

Voice lines (optional)
Right-click > Open voice folder, then drop audio files named by category:
  greet_*.ogg  click_*.ogg  drag_*.ogg  drop_*.ogg  idle_*.ogg  dance_*.ogg  sit_*.ogg
(ogg/mp3/wav/m4a). Her mouth lip-syncs to the audio. Then Right-click > Reload voices.

Free Miku VRM models that work (download needs a free pixiv/BOOTH account)
- ROLOCK "Hatsune Miku" VRM (free, "use freely", PCL): https://booth.pm/ja/items/6690538
- Daily-style Miku VRM (free, personal use, VN3): https://booth.pm/ja/items/7262880
- rurune-style Miku VRM (free, mod OK, no redistribution): https://booth.pm/ja/items/7253804
- Dahlia "Hatsune Miku V4X" (free, VRoid Hub, non-commercial): https://hub.vroid.com/characters/7032412562763742257/models/8129529860751927903
All must follow Crypton's Piapro Character License / character guidelines (non-commercial fan use).

Animations: 15 .vrma clips from https://shapeweld.com/tools/vrm-animations (free to use).```
