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
- Click: reaction (wave / happy / bashful / bow). Click 5 times fast: backflip.
- Drag: pick her up. Release: she falls back to the taskbar. Works across monitors: drop her on any display
  and she stands on that display's taskbar/Dock; she also wanders to a monitor right next to hers on her own.
- Throw her: she bounces off the outer edges of your screens (walls and ceiling), not off into nowhere.
- Middle-click: ragdoll mode. She goes limp and flops onto the taskbar. Drag any part of her around
  (she dangles from where you grabbed), throw her into the screen edges, across monitors. Middle-click
  her again and she gets back up.
- Double-click: dance.
- Right-click her or the tray/menu bar icon: menu (dance, sit, bow, size, walk on/off, bubbles, load model, voices, quit).
- She idles, walks along the taskbar, sits on the taskbar edge, dances, follows your cursor with eyes and head, blinks.

Voice lines (optional)
Right-click > Open voice folder, then drop audio files named by category:
  greet_*.ogg  click_*.ogg  drag_*.ogg  drop_*.ogg  idle_*.ogg  dance_*.ogg  sit_*.ogg  ragdoll_*.ogg  getup_*.ogg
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
