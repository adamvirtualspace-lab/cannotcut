<p align="center"><img src="crates/cannotcut-app/assets/icon-256.png" alt="" width="96"></p>

<h1 align="center">cannotcut</h1>

<p align="center">
  <b>A fast, simple video editor for Windows.</b><br>
  Cut clips, stack layers, add titles and transitions, and export to MP4.
</p>

<p align="center">
  <a href="https://github.com/adamvirtualspace-lab/cannotcut/actions/workflows/windows.yml"><img alt="Windows build" src="https://github.com/adamvirtualspace-lab/cannotcut/actions/workflows/windows.yml/badge.svg"></a>
  <a href="#licence"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue"></a>
</p>

<p align="center">
  <img src="docs/images/editor.png" alt="cannotcut editing a project with a title and a picture-in-picture over gameplay footage" width="100%"><br>
  <sub>Gameplay footage from <a href="https://www.youtube.com/watch?v=_KMj_SG7-Vc">AdamRoadTrips</a>.</sub>
</p>

## Get it

1. Open the [latest build](https://github.com/adamvirtualspace-lab/cannotcut/actions/workflows/windows.yml?query=branch%3Amain) (pick the newest green run).
2. Download **cannotcut-windows-…** under *Artifacts* and unzip it. Inside are two ways to get cannotcut:
   - **`cannotcut-…-setup.exe`**: the installer. No admin needed; it adds cannotcut to the Start menu (and the desktop, if you like) and to *Settings → Apps* for uninstalling.
   - **`cannotcut-…-portable.zip`**: unzip it anywhere, even a USB stick, and run `cannotcut.exe`. It keeps its settings in its own folder and leaves nothing on the computer.

Windows may warn that the installer is from an unknown publisher, because it isn't code-signed. Click *More info → Run anyway*.

## What it can do

**Edit**
- Import files into the *Media* panel, with the button or by dropping them on the window; they are saved with the project, used or not
- Photos come in at 5 seconds and can be made as long as you like; sideways phone photos are turned upright
- See media as a list, a table (created, format, size, length) or a grid of pictures, sorted by any of those, ascending or descending, and as large as you like
- Zoom the timeline with the slider over it, or <kbd>Ctrl</kbd>+mouse wheel; it pans by itself when you drag against its edge
- Sort media into folders: drag it in (<kbd>Ctrl</kbd>- or <kbd>Shift</kbd>-click picks several), or drop a whole folder from Explorer
- Drag media from there onto the timeline (or double-click it), on as many tracks as you like
- Use most video and sound files (MP4, MOV, MKV, WebM, AVI, MP3, WAV, M4A, FLAC, OGG and many more); anything else FFmpeg can read is under *All files*
- Move, trim, split and delete clips; select several and drag them together
- Click a picture in the viewer to select its clip
- Type exact values into any number in *Details*, sums too: `120*2` gives 240
- Push one clip into another to crossfade them, picture and sound; drag a transition onto it to change how
- Attach notes, captions and overlays to the clip below, so that they move along with it; or be told what an edit left behind
- Hide a whole track with its eye button, mute it with the speaker (hold the speaker for the whole track's volume), or delete it with the bin
- Add tracks above or below the others with the + buttons beside them; drag a track by the dots at its left to move it up or down
- Select several clips and change them all at once in *Details*: text font and size, colour, position, shadows, speed, volume and more
- Right-click a clip or media to put another file in its place; its length, look and keyframes stay
- See all captions in the *Subtitles* tab: find and replace words, import `.srt` and `.vtt`, export `.srt`
- Light up each word of a caption as it is spoken, in a colour of your own, with one clip a line
- Take time out of every track at once, or add some: <kbd>Shift</kbd>+drag on the ruler, then right-click it
- Tighten the pauses in a voice, shown on the timeline before anything is cut
- Put markers on the ruler (<kbd>M</kbd>), and copy them as YouTube chapters
- Undo and redo (up to 500 steps); work is saved to a spare copy each minute, in case of a crash

**Make it look good**
- Layer videos and move, resize, stretch, rotate, slant or fade each one, by dragging handles on the picture or in *Details*
- Use videos with transparency (such as ProRes 4444 MOVs with alpha); switch it off per clip
- Animate any of those with keyframes, each on its own
- Give clips and text a drop shadow, outline, inner line or inner shadow; shadows can follow one project light or another clip's shadow
- Put a backdrop behind text: a box that fits itself to the words, with its own colour, opacity, space and roundness
- Stabilize handheld video: smooths its position, rotation and warping, together or any of them, or holds it still
- Animate text in, out and on a loop, by character, word or line (typewriter, pop, slide, wave and more), every value keyable
- Add boxes and circles, by a click or by dragging them onto the picture or a track, in any colour, each corner as round as you like, to cover something or as a background; or have them blur what is under them
- Copy a clip and paste only its look, or parts of it, onto others
- Pick colours for text, shapes, shadows and outlines on a colour wheel, by RGB values, or with an eyedropper from the picture
- Add text titles that wrap by themselves, with emoji in colour, and transitions in and out from about 40 presets (dissolves, pushes, zooms, spins, shapes, flashes); tweak them and save your own
- Set text in any font installed on your PC; arrows, ticks and other symbols a font lacks come from one that has them
- Speed clips up or slow them down (0.1× to 10×)
- See how loud it plays on a level meter beside the timeline; a red light says when it gets too loud
- Set how loud each clip is, up to 400%, and key it to fade or to dip music under talk
- Change a clip's pitch, or undo what its speed did to it
- Soften a voice's harsh S sounds and the thump of its P sounds, and hear only what that takes away
- Match how loud clips are, fade them by their corners, and dip music under a voice by itself
- Take the vocals out of a stereo song, or keep only them (works best when the singer is in the middle of the mix)
- Grade colour: exposure, shadows to highlights, hue and vibrance, HSL per colour, lift/gamma/gain wheels and curves, plus blur, sharpen and vignette; every slider keyable
- Start from a ready-made look: black & white, warm, cool, vivid, faded, film or dream

**Finish**
- Set the film's frame rate at any time: everything keeps its place in time
- Pick the canvas (16:9, 9:16, 4:5, 1:1 or any size) and scale landscape clips to fill a portrait film; they stay sharp
- Export to MP4, up to 4K, and see how loud the film is first
- Save a frame as a picture with the camera button, for a thumbnail
- Save projects as `.otio` files, which other editors can open too
- Go back to a recent project from *Menu → Recent projects*

**Let an AI agent edit**
- Claude Code, opencode or any MCP client can add clips, sound files and text, trim, grade, animate, add transitions and keyframes, look at frames, and export (see [below](#let-an-ai-agent-edit))

**Make it yours**
- Move panels around, hide them, or drag them into their own windows
- Pick your accent colour, font, and UI size in *Menu → Appearance*
- Works on small screens too:

<p align="center">
  <img src="docs/images/compact.png" alt="cannotcut in a small window, halfway through a wipe transition" width="60%">
</p>

## Keyboard shortcuts

| Keys | What it does |
|---|---|
| <kbd>Space</kbd> | Play / pause |
| <kbd>←</kbd> <kbd>→</kbd> | Step one frame |
| <kbd>Ctrl</kbd>+<kbd>B</kbd> | Split the clip at the playhead |
| <kbd>Delete</kbd> | Delete selected clips |
| <kbd>M</kbd> | Put a marker at the playhead; again to name it |
| <kbd>I</kbd> / <kbd>O</kbd> | Start / end a range at the playhead |
| <kbd>Ctrl</kbd>+<kbd>C</kbd> / <kbd>X</kbd> / <kbd>V</kbd> | Copy / cut selected clips, paste them at the playhead |
| <kbd>Ctrl</kbd>+<kbd>Z</kbd> / <kbd>Ctrl</kbd>+<kbd>Y</kbd> | Undo / redo |
| <kbd>Ctrl</kbd>+<kbd>S</kbd> | Save (with <kbd>Shift</kbd>: as the next version) |
| <kbd>Ctrl</kbd>+<kbd>[</kbd> / <kbd>]</kbd> | Hide or show the left / right panel |
| <kbd>Ctrl</kbd>+mouse wheel | Zoom the timeline |
| <kbd>Shift</kbd>+mouse wheel | Scroll the tracks up and down |
| <kbd>Shift</kbd>+drag a corner in the viewer | Shapes: keep the proportions. Videos and text: stretch freely |
| Mouse wheel / middle-button drag in the viewer | Zoom the picture / move it around |
| <kbd>Ctrl</kbd>+<kbd>0</kbd> | Fit the picture in the viewer again |
| <kbd>F11</kbd> | Show the viewer full screen (<kbd>Esc</kbd> to leave) |

## Let an AI agent edit

`cannotcut-mcp.exe` (next to `cannotcut.exe`) is an [MCP](https://modelcontextprotocol.io) server. Add it to your agent:

- **Claude Code:** `claude mcp add cannotcut -- "C:\path\to\cannotcut-mcp.exe"`
- **opencode:** in `opencode.json`:
  ```json
  { "mcp": { "cannotcut": { "type": "local", "command": ["C:\\path\\to\\cannotcut-mcp.exe"] } } }
  ```

Then ask it things like *"add intro.mp4, put a title over the first 3 seconds that types itself in, and make it warmer"*.

- **With cannotcut open**, the agent edits what's in the window. You watch it happen, and <kbd>Ctrl</kbd>+<kbd>Z</kbd> undoes it. It doesn't save unless asked.
- **With cannotcut closed**, it edits a `.otio` project file and saves after every change.

The agent can only reach cannotcut from your own computer, never over the network.

## Build it yourself

You need Windows 10 or 11, and these four things:

1. [Rust](https://rustup.rs)
2. [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) (pick *Desktop development with C++*)
3. [LLVM](https://github.com/llvm/llvm-project/releases) (the `LLVM-…-win64.exe` installer)
4. [FFmpeg](https://github.com/BtbN/FFmpeg-Builds/releases/tag/latest): get `ffmpeg-n8.1-latest-win64-lgpl-shared-8.1.zip` and unzip it to `C:\dev\ffmpeg`

Tell Rust where FFmpeg and LLVM are (run once in PowerShell):

```powershell
[Environment]::SetEnvironmentVariable('FFMPEG_DIR', 'C:\dev\ffmpeg', 'User')
[Environment]::SetEnvironmentVariable('LIBCLANG_PATH', 'C:\Program Files\LLVM\bin', 'User')
[Environment]::SetEnvironmentVariable('Path', [Environment]::GetEnvironmentVariable('Path', 'User') + ';C:\dev\ffmpeg\bin', 'User')
```

Then open a **new** terminal in this folder and run:

```powershell
cargo run --release -p cannotcut-app
```

The first build takes 10–15 minutes. After that it's quick.

<details>
<summary><b>Something went wrong?</b></summary>

- **Download stuck at "Updating crates.io index"**: add this to `%USERPROFILE%\.cargo\config.toml`:
  ```toml
  [http]
  multiplexing = false
  timeout = 60
  [net]
  retry = 10
  ```
- **Build fails in `ffmpeg-sys-next`**: check the two paths above, then open a new terminal.
- **"avcodec-62.dll was not found"**: FFmpeg's `bin` folder isn't on your `Path`. Copy its DLLs next to `cannotcut.exe` instead.

</details>

<details>
<summary><b>For developers</b></summary>

- Run the tests: `cargo test --workspace`
- Make the installer and portable zip: `powershell -ExecutionPolicy Bypass -File package.ps1` (lands in `target\dist`). The installer needs [Inno Setup 6](https://jrsoftware.org/isdl.php); without it you get just the zip
- Changed the icon? Edit and run `python crates/cannotcut-app/assets/make_icon.py` (needs Pillow)
- Changed dependencies? Update the licence list: `python crates/cannotcut-app/licences/rust_libraries.py`
- Command-line options: a project or media files to open, `--at=<frame>`, `--play`, `--export=<file.mp4>`, `--no-sound`, `--cpu-viewer`
- Time an export: `cargo run --release -p cannotcut-export --example export_part -- <project.otio> <film.mp4> <from second> <seconds> 2160`
- Set `CANNOTCUT_FRAME_LOG=<file>` to log how long each frame takes to draw

| Folder | What's in it |
|---|---|
| `crates/cannotcut-app` | The editor window |
| `crates/cannotcut-timeline` | Clips, tracks, undo, and `.otio` files |
| `crates/cannotcut-media` | Reading and writing video (FFmpeg) |
| `crates/cannotcut-audio` | Mixing and playing sound |
| `crates/cannotcut-export` | Exporting to MP4 |
| `crates/cannotcut-control` | What AI agents can ask for, and how they reach the editor |
| `crates/cannotcut-mcp` | The MCP server agents start |
| `installer` | The Inno Setup script for the installer |

</details>

## Licence

cannotcut is [MIT licensed](LICENSE). It also uses FFmpeg (LGPL 3.0), the fonts Anton SC, Antonio, Oswald, Inter and Roboto (SIL OFL 1.1), and [Tabler Icons](https://tabler.io/icons) (MIT). See *Menu → About and licences* in the app for everything.
