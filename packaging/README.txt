MikuMate - a free Desktop Mate style desktop mascot for any VRM model
=====================================================================

Windows: unzip, run MikuMate.exe. If SmartScreen warns: More info > Run anyway.
macOS:   unzip, drag MikuMate.app to Applications. One app for Apple Silicon and Intel Macs.
         First launch: right-click MikuMate.app > Open > Open (it is not notarized by Apple).
         If macOS says it is "damaged", run in Terminal:
           xattr -cr /Applications/MikuMate.app
         She lives in the menu bar (teal M icon), not the Dock.

First launch asks for a .vrm file (VRM 0.x and VRM 1.0 both work). Or drop one into the
"models" folder next to MikuMate.exe (Windows) or into
~/Library/Application Support/MikuMate/models (macOS).

Controls
- Hover her: the window becomes clickable only over her body, the rest of the screen stays click-through.
- She jumps in onto your taskbar/Dock and sits on its edge.
- Drag her by the head or by the body. While you drag, she snaps onto things under her feet:
  - the top edge of a window or a taskbar: let go and she sits there, legs dangling. When the
    window moves she rides along; maximize, minimize or close it and she falls off;
  - the outer left/right edge of your screens: let go and she hides behind it. Move the cursor to
    that edge and she peeks out and waves; move it away and she ducks back;
  - anywhere else: she falls. Throw her and she bounces off the outer edges of your screens.
    She lands on a window she falls onto (and sits on it) or on the taskbar/Dock below her.
- Sitting on a window: click another window with the cursor over it and she hops across to it.
- Click her: a reaction (wave / happy / bashful / bow; while sitting, a smile).
- Pat her head: stroke the cursor back and forth over it. Every 10 strokes, a heart.
- After a click or pats, hover over one of her hands and she reaches for the cursor (for 10 s).
- Middle-click: ragdoll mode. She goes limp and flops onto the taskbar. Drag any part of her around
  (she dangles from where you grabbed), throw her into the screen edges, across monitors. Middle-click
  her again and she gets back up where she lies.
- Right-click her or the tray/menu bar icon: menu (wave, dance, sit, bow, backflip, size,
  sit on windows on/off, bubbles, load model, voices, quit).
- She follows your cursor with eyes and head while it is on her monitor, and blinks.

Voice lines (optional)
Right-click > Open voice folder, then drop audio files named by category:
  greet_*  click_*  drag_*  hair_*  drop_*  sit_*  pat_*  hop_*  peek_*  dance_*  bye_*  ragdoll_*  getup_*
(ogg/mp3/wav/m4a). Her mouth lip-syncs to the audio. Then Right-click > Reload voices.

Something went wrong? Send mikumate.log (this run), mikumate.prev.log (the run before) and crash.log
from the settings folder below.

Settings are kept in %APPDATA%\MikuMate (Windows) or ~/Library/Application Support/MikuMate (macOS),
the same place as MikuMate 1.x, so your model, size and voices carry over.

Free Miku VRM models that work (download needs a free pixiv/BOOTH account)
- ROLOCK "Hatsune Miku" VRM (free, "use freely", PCL): https://booth.pm/ja/items/6690538
- Daily-style Miku VRM (free, personal use, VN3): https://booth.pm/ja/items/7262880
- rurune-style Miku VRM (free, mod OK, no redistribution): https://booth.pm/ja/items/7253804
- Dahlia "Hatsune Miku V4X" (free, VRoid Hub, non-commercial): https://hub.vroid.com/characters/7032412562763742257/models/8129529860751927903
All must follow Crypton's Piapro Character License / character guidelines (non-commercial fan use).

Animations: 15 .vrma clips from https://shapeweld.com/tools/vrm-animations (free to use).
Font: DejaVu Sans (Bitstream Vera / DejaVu license).
