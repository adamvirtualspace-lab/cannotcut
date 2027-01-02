# Code map

A short guide to the code: what each file holds, its main types and functions,
and how an edit, a frame or a file travels through them. Read this first; open
only the files a change needs.

- **What the app does, building it, shortcuts:** [README.md](README.md).
- **Keep this file current:** when a file, a main type or a flow changes,
  update its line here in the same commit.

Line counts are approximate (December 2026).

## Packages

| Package | Uses | What |
|---|---|---|
| `cannotcut-timeline` | none of ours | Clips, tracks, edits, undo, nesting, keyframes, looks and the `.otio` format. No FFmpeg, no UI. |
| `cannotcut-media` | none of ours | FFmpeg: scrubbing, decoding, reading sound, writing MP4. |
| `cannotcut-audio` | timeline, media | Mixes a timeline's sound and plays it; keeps time for playback. |
| `cannotcut-export` | timeline, media, audio | Draws whole frames on the CPU and makes the film. Also draws titles for the viewer. |
| `cannotcut-control` | timeline, media, export | The tools an AI agent can call, and the link to a running editor. |
| `cannotcut-mcp` | timeline, media, export, control | `cannotcut-mcp.exe`: the MCP server over stdin/stdout. |
| `cannotcut-app` | all but mcp | `cannotcut.exe`: the iced 0.14 window. |

The engine packages never depend on the UI. Test with `cargo test --workspace`;
run with `cargo run --release -p cannotcut-app`. `package.ps1` and
`installer/cannotcut.iss` make the portable zip and the installer;
`.github/workflows/windows.yml` does the same on every push.

## Ideas used everywhere

- **Time is whole frames** at the timeline's `Rate` (an exact fraction). That
  includes `Clip::source_start`. `Clip::media_frame` turns an offset in a clip
  into a frame of its media's own rate. Sound has no frames, so a sound file's
  media is given the project's rate.
- **Every change is one `Edit`** applied through `History`. That makes it
  undoable, whether it came from a drag, a key or an agent.
- **`Media` is one of four things:** a file (`target`), another project
  (`project`, linked by path or kept inside), words (`title`), or missing.
- **`Asset` is media at hand:** what has been imported (`Timeline::assets`), on the
  timeline or not. Saved under `metadata.cannotcut.assets`; the Media panel lists it.
  Its `folder` is a path (`Music/Intro`) in `Timeline::folders`, which are the
  project's own, not folders on disk.
- **The main track** (`Timeline::main_track`) is the lowest magnetic video track, else the
  lowest video track. A new project's is track 0; others can go under it, and
  `Edit::MoveTrack` reorders them. Magnetic means clips keep together.
  Video tracks are stacked bottom first; clips on `TrackKind::Audio` tracks are
  only heard. `Track::muted` silences a track; `Track::hidden` leaves its pictures
  out of the viewer and exports.
- **Sizes and places are shares of the frame**, so preview and export agree at
  any resolution.
- **Looks are drawn twice:** on the GPU in `viewer.wgsl` and on the CPU in
  `cannotcut-export` / `cannotcut-media/src/export.rs`. Change both together.

## cannotcut-timeline/src

| File | Lines | Holds |
|---|---|---|
| `lib.rs` | 73 | Modules and what is exported. |
| `model.rs` | 1080 | `Rate` (`rescale`), `Media`, `Asset`, `ClipId`, `Clip` (`transform_at`, `grade_at`, `style_at`, `volume_at`, `pose_at`, `source_at`, `media_frame`), `Item`, `TrackKind`, `Track` (`clips`, `free_start`, `clip_at`), `Timeline` (`tracks`, `clip`, `canvas`, `light`, `same_as`, `next_picture_change`). |
| `edit.rs` | 2730 | `Edit` (every kind of change), `Timeline::apply`, `NewClip` (`whole`, `from_asset`, `title`), `place_asset` / `append_asset` / `track_for` (the edit that puts an asset on a track), `Placement`, `Edge`, `EditError`, `trim_range`, `compound`; `History` (`apply`, `apply_onto_last` for typing, `undo`, `redo`). |
| `nest.rs` | 1710 | Projects inside projects: `Nested`, `Projects`, `Timeline::load`. What plays: `shots_at` → `Shot` (every picture at a frame), `first_shot` (gives the film its shape), `sounds` → `Sound` (every stretch heard, in samples), `Swell` (keyed volume, fades), `frame_to_sample`. |
| `otio.rs` | 1660 | `.otio` JSON: `save`, `to_otio`, `from_otio`. Our own data sits under `metadata.cannotcut`; what other editors wrote is passed through. |
| `transform.rs` | 714 | `Transform`, `Affine`, `Framing` (transforms through nests); the keyframes everything uses: `Keyed`, `Keyframes`, `Property`. |
| `transition.rs` | 971 | `Transition`, `Recipe` (motion, shape, ease, dip…), `presets`, and what a frame of one looks like: `Phase`, `Reveal`, `Mask`, `Wash`. |
| `grade.rs` | 988 | `Grade` (sliders, `Curve`, `Wheel`, colour bands, filters), `SETTINGS`, `LOOKS`, `GradeProperty`. The colour maths of the CPU side. |
| `style.rs` | 441 | `Style`: `Shadow` and `Line`, outside and inside; `Backdrop`, the box behind words; `StyleProperty`. `has_edges` is without the backdrop, which needs no distance field. |
| `subtitles.rs` | 446 | Tracks of captions: `subtitle_tracks` (which are), `subtitle_lines`, `find` and `rewrite` over several lines, `read_srt` / `write_srt`, `import`. |
| `ripple.rs` | 507 | Time out of, or into, every track at once: `Change`, `sped` (pictures played faster in place of a cut), `carried` (words, shapes and music, not cut), `music_tracks`, `Fit`. Behind `Edit::RemoveTime` and `Edit::InsertTime`. |
| `retime.rs` | 270 | `Edit::SetRate`: the timeline at another frame rate, every count of frames made anew. The editor's own (playhead, view, range) follow in `App::follow_rate`. |
| `markers.rs` | 145 | `Marker`, `Timeline::markers` (kept as OTIO markers), `chapters` for YouTube. |
| `steady.rs` | 600 | A clip's shake taken out: `Shake` (how the camera moved and the picture bent, frame to frame, kept in the project), `Steady` with its `Smoothing` (which `Parts`, how smooth, most zoom); `at` a media frame gives a `Read`, reaching drawing as `Drawn::steady`. |
| `looks.rs` | 118 | `paste_look`: parts (`Part`) of a clip's look for another. |
| `rest.rs` | 129 | Keeps what a file has that we do not know, to write it back. A new key of ours goes in `known`. |
| `title.rs` | 339 | `Title` (words, `TitleFont`, size, colour, wrap); with a `Plate` it is a shape instead: a box with a roundness for each corner. `Plate::hides` (`Hide`) has it blur what is under it, or show it in big pixels, instead of its colour. Shapes go wherever text does (drawing, shadows, transitions); the viewer's shader draws them itself (`YuvPicture::shape`, `plate_distance`), a film `draw_plate`; `Edit::SetMedia` changes them. |
| `animate.rs` | 801 | Text animation: `Animator` in three `Slot`s (`TextAnimation`), `Pose` (each letter's place at a frame), `text_presets`. |

## cannotcut-media/src

| File | Lines | Holds |
|---|---|---|
| `lib.rs` | 635 | `Scrubber` (`open`, `request`, `set_output`, `set_max_preview`, `set_playing`, `rest`): a decode thread per open file; the latest request wins. `Event`, `ClipInfo`, `Picture`, `Pixels`. |
| `session.rs` | 900 | `Session`: one open video. Seeking, stepping, hardware decoding (`Device`, `DecoderSource`), `PictureCache`. `video_stream` picks the pictures to show and passes over cover art. |
| `gate.rs` | 117 | `Gate`: how many files may be opening or closing at once. |
| `spread.rs` | 196 | `spread`: rows of a picture shared between threads, which are kept and shared by all (`Workers`); `give_way`: run below other programs. |
| `resize.rs` | 124 | `Resizer`: pictures to another size and format (swscale, on several threads). |
| `timing.rs` | 73 | `timed`, `report`: where an export's time goes, with `CANNOTCUT_EXPORT_TIMES` set. |
| `shake.rs` | 421 | `measure_shake`: how the camera moved, from corners followed from frame to frame, and how the picture bent besides (`bending`). |
| `audio.rs` | 417 | `AudioReader` (stereo f32 at any rate, from any sample), `Waveform` (peaks for drawing). |
| `export.rs` | 2070 | `probe` → `MediaFacts` (what a file holds; works for sound alone), `picture_size`, `ClipReader` (full-size sequential decode), `FilmPicture` (`lay_over`, `adjust`, `recolor`, `paint`, `hide` for shapes that blur), `png`, `FilmWriter` (H.264 + AAC in MP4). |

Examples: `scrub_bench` (latency; run `--sweep` and `--verify` after touching
seeking), `frame_dump`, `memory_probe`, `waveform_time`.

## cannotcut-audio/src

| File | Lines | Holds |
|---|---|---|
| `lib.rs` | 858 | `Player` (`play`, `replace`, `stop`, `position`, `choose`): a thread feeding the sound card through a ring; `position` is the playback clock. `output_devices`, `Status`. |
| `mixer.rs` | 505 | `Mixer`: `Timeline::sounds` mixed into blocks of samples, for playing and for export. |
| `stretch.rs` | 152 | `Stretcher`: changes a sound's length and so its pitch (`Clip::pitch`), without its speed. |
| `limiter.rs` | 114 | `Limiter`: turns down only the peaks (`Clip::limit`). |
| `loudness.rs` | 319 | `measure_sound` → `Measured` (LUFS, peaks), of all that is heard or of a clip or track (`Heard`); `clip_loudness`, `usual_loudness`, `matched`. |
| `pauses.rs` | 216 | `find_pauses`, and `dipped`: music turned down under a voice, as volume keyframes. |
| `sync.rs` | 192 | `Tone` and `Listener`: measuring how late an output is heard. |
| `vocals.rs` | 242 | `Splitter`: takes the voice out of a song or leaves it alone (`Vocals`, a clip's setting), by what the channels share, frequency by frequency. |

## cannotcut-export/src

| File | Lines | Holds |
|---|---|---|
| `lib.rs` | 927 | `Export::start` → `Event`s, `still`, `draw_stills`, `sheet` (frames for agents), `frame_rgb` / `frame_png` (one at full size), `Gatherer` (reads a frame's clips), `grade_shots`, `Composer` (lays the frame together). |
| `choices.rs` | 199 | `Options`, `Resolution`, `Quality`. |
| `title.rs` | 676 | `draw_title`, `draw_posed_title`, wrapping (`set_rows`). `Block`: the room words are set in, and the box behind them (`Block::backdrop`), for the viewer (`viewer::backdrop_layer`, a layer of its own) and a film (`paint_backdrop`). |
| `fonts.rs` | 289 | Shipped and installed fonts, and fallbacks for missing characters. |
| `shape.rs` | 382 | `Shape`: distance fields that shadows and lines follow. |
| `awake.rs` | 50 | Keeps the computer awake during an export. |
| `steadying.rs` | 60 | `measured_shake` of a clip's part of its media, for `Steady`. |

## cannotcut-control/src and cannotcut-mcp/src

| File | Lines | Holds |
|---|---|---|
| `control/lib.rs` | 545 | `run(host, tool, args)` and `Host`, implemented by the editor and by `FileHost`. `import(path, rate)` → `Asset`: looks into a file, for the editor too. |
| `control/tools.rs` | 630 | Each tool's name, description and arguments. |
| `control/change.rs` | 1070 | Tools that edit: `add_media`, `add_text`, `set_clip`, `set_grade`… |
| `control/batch.rs` | 165 | `batch`: steps tried on a `Draft` first, then one `Edit::Many`; `"$1"` is what step 1 made. |
| `control/captions.rs` | 112 | Tools for captions and `.srt` files. |
| `control/sound.rs` | 138 | Tools that listen: `measure_sound`, `match_loudness`, `find_silences`, `dip_music`. |
| `control/steady.rs` | 255 | `stabilize`: measures on a thread that outlasts the request, keeps what it found (`JOBS`). |
| `control/read.rs` | 418 | Tools that look: `get_project`, `get_clip`, `list_options`, `media_info`. |
| `control/args.rs` | 117 | `Args`: arguments with clear errors. |
| `control/link.rs` | 132 | `Contact` (port and token of a running editor), `settings_folder`. |
| `mcp/main.rs` | 207 | The MCP server; picks live or file. |
| `mcp/live.rs` | 92 | `Live`: talks to the open editor. |
| `mcp/files.rs` | 216 | `FileHost`: edits a project file, saving after each change. |

A new tool needs an entry in `tools.rs` and a branch in `change.rs` or `read.rs`; one that makes
one edit also goes in `EDITS`, so `batch` takes it. Slow work is given back as `Reply::Work`; work before a change as `Reply::First`, after which the request is carried out again.

## cannotcut-app/src

| File | Lines | Holds |
|---|---|---|
| `main.rs` | 7740 | `App` (all state), `Message`, `update` → `handle` (one big match), `media_event`, `subscription` (keys, ticks, windows), `view`. Also projects (`adopt_project`, `save_project`, `step_inside`, `step_out`), sources, playback, file dialogs, and the leave, export and compound dialogs. Command-line flags are constants at the top. |
| `panels.rs` | 3670 | What the panels show: `layout` (`docked` / `stacked`), `media_panel` (tabs: Media, Text, Shapes, Transitions, Effects), `details_panel` (`clip_details`, `transform_controls`, `grade_controls`, `style_controls`, `animation_controls`…), `tools`, `transport`. |
| `media_panel.rs` | 1270 | The Media tab: `media_list` as `media_rows`, `media_table` or `media_grid` (`MediaLook`: view, `SortBy`, direction, zoom; kept in the settings), `sort`. Folders: `shown_folder`, `folder_path`, `FolderAction` → `folder_action`, `drop_in_folder`, `pick_media` (Ctrl/Shift), `files_in` (a folder on disk). `look_into_media` reads file dates, sizes and grid pictures in the background into `MediaFacts`. |
| `timeline_panel.rs` | 2820 | `TimelinePanel`: draws ruler, lanes, clips and waveforms; turns the pointer into `Action`s (`Gesture`, `Hit`, `snap`, `trim`, `relocate`, `relocate_all` for a selection (`Edit::MoveTogether`), `bring` for media dragged in, `pan` when a drag reaches an edge, `ghosts` for clips held where there is no room). `View` is the zoom; `zoom_level` / `at_zoom_level` tie it to the slider (`zoom_control` in `panels.rs`). |
| `film_tools.rs` | 559 | `FilmAction`: markers and chapters, the range on the ruler, adding and taking out time, "Tighten pauses", saving a frame, "Paste look", and their dialogs (`Asking`). `Band`: what the timeline shows of the range and the pauses. |
| `sound_tab.rs` | 523 | `SoundAction`: pitch, fades, loudness and dipping in the Audio tab; the film's loudness in the export dialog. `off_thread` runs work beside the window. |
| `subtitle_panel.rs` | 571 | The Subtitles tab (`SubtitleAction`): the list (only lines in view are made), find and replace, `.srt`; `track_menu`, right-click on a track's buttons. |
| `steady_tab.rs` | 300 | Stabilize in the Clip tab (`SteadyAction`): measures off the UI thread, keeps what was measured of each file. |
| `autosave.rs` | 359 | A copy of unsaved work each minute, ten kept a project, and what to offer after a crash. |
| `context_menu.rs` | 268 | `context_menu`: a menu where something is right-clicked. |
| `lane_bar.rs` | 550 | The tracks' scroll bar, and `Scrolled`, which moves the track buttons along. `TrackGrips`: the handles that move tracks. |
| `viewer.rs` / `viewer.wgsl` / `hide.wgsl` | 1354 / 513 / 58 | The GPU viewer: `YuvPicture`, `Composite` (all layers), `Pipeline`; with a shape that blurs, layers are drawn into a `Stage` first and averaged from there (`Composite::render`); `renderer_probe` tells if the GPU path works. |
| `frame_view.rs` | 132 | `FrameView`: how the viewer looks at the frame (zoom, pan, pixel for pixel); used by `Composite` and `Gizmo`. `Form::closer` asks decoders for sharper pictures when zoomed in. |
| `shape_drop.rs` | 114 | `ShapeDrop`: a shape dragged from its list over the viewer (`Carried::Shape`, `App::drop_shape`); over the tracks `TimelinePanel::bring_shape` takes it. |
| `gizmo.rs` | 849 | Handles on the picture: move, scale, stretch, slant, turn. `Gizmo::apart`: a shape's corners resize freely, and in proportion with Shift; other pictures the other way round. |
| `together.rs` | 254 | Several selected clips changed at once: `selected_clip` is the first, which Details shows; `App::each_selected` makes the edit for all, `with_*` carry only what changed. `sole_clip` is for what needs exactly one (handles, words, keyframes). |
| `number_box.rs` | 318 | Typed values with sums; `NumberKey` names each value (set in `App::number_set`). |
| `color_wheel.rs` | 271 | `ColorWheel` (`color_controls` in `panels.rs`), `Ink`: which of a clip's colours it is for (words or shape, shadows, lines), HSV and back, and the eyedropper (`under_pointer`). |
| `grade_widgets.rs` | 349 | Curve editor and colour wheels. |
| `copies.rs` | 259 | Copy, cut and paste of clips. |
| `control.rs` | 341 | Serves agents: a local listener, and `Live`, the editor as a `Host`. |
| `dock.rs` | 432 | Docked panels: `Part`, take out, put back, save. |
| `placement.rs` | 222 | Where panel windows were on screen. |
| `title_bar.rs` | 542 | Windows title bar, icon and snap layouts. |
| `fit.rs` | 258 | Rows that shrink: full, compact, then into a menu. |
| `motion.rs` | 963 | `Tween`, `Glide`, the app's `Button` with its splash, `Wipe`. |
| `theme.rs` | 630 | Colours, fonts, button styles, UI scale. |
| `appearance.rs`, `about.rs`, `sound_output.rs` | 203, 158, 312 | Those dialogs. |
| `settings.rs` | 358 | `settings.json`: sound, look, layout, export, media view, recent projects (`remember_project` when one is opened or saved; listed by `recent_menu` in `panels.rs`). |
| `icons.rs` | 124 | `Icon`: Tabler SVGs in `icons/`. |
| `level_meter.rs` | 200 | The level meter right of the lanes: `Levels` fed each play tick from `Player::levels` (peaks noted by the sound callback, taken when heard). |
| `frame_meter.rs` | 180 | How smoothly the window draws (`CANNOTCUT_FRAME_LOG`). |
| `web_search.rs` | 142 | Opens a web search, for missing fonts. |

## Flows

**Importing files.** Import button → `pick_clips` → `FilesChosen` → `adding` →
`add_next`, one file at a time: `cannotcut_control::import` on a thread →
`Imported` → `Edit::AddAssets`. Files dropped on the window arrive as
`FilesChosen` too; a folder among them is looked through by `add_files` →
`FilesFound`. Nothing goes on the timeline, except files named on the
command line (`append_asset`).

**Media onto the timeline.** Pressing media in `media_list` → `AssetGrabbed` →
`App.asset_drag`, moved by `AssetDragged`. The timeline panel is given it as
`Bringing`, works out the edit (`bring`) and tells `Action::Bring` (previewed),
then `Action::Drop` → `place_asset`. Double-clicking appends it. The first video
placed sets the project's frame rate (`Edit::SetRate`). Agents' `add_media` uses
the same `import` and `Timeline::place_asset`.

**An edit.** `Message` → an `Edit` → `App::edit` → `History::apply` →
`timeline_changed` (stops playing, tidies the selection, `show_playhead`).
Edits to sound alone go through `sound_edit`, which keeps playing with
`Player::replace`. While dragging, `Preview` or a `…_drag` field shows the
result; the `Edit` is made on release.

**Taking time out.** Shift+drag on the ruler, or `I` and `O` → `Action::Range` → the ruler's
right-click menu → `Edit::RemoveTime`. "Tighten pauses": `find_pauses` off the thread → shown as
`Band`s, each kept or not by a press on the ruler → one `Edit::RemoveTime` with all of them. Clips
are cut, or pictures sped up; words, shapes and music tracks are `carried` whole.

**Sound measured.** `sound_tab.rs` and `control/sound.rs` both mix with the `Mixer` that plays,
off the UI thread, and turn what they find into ordinary edits.

**Crossfades.** Dragging a clip into the one it touches: `relocate` → `cross` in the
timeline panel (holds for `CROSS_RESISTANCE`, then follows) → `Edit::Cross`. The
clip before is shortened by the overlap and the next gets a `Transition` with
`overlap`; `Timeline::lift` gives the frames back when either is moved or deleted.
`Timeline::sounds` fades the two (`with_crossfades`, `fade`). A transition dragged
from its list (`Carried::Transition`) lands through `dress` → `Edit::SetTransition`.

**Showing a frame.** `show_frame(at)` → `Timeline::shots_at` → a `Layer` per
shot. Titles are drawn by `title_shown`; files get a `Source` (a `Scrubber`,
at most `MAX_OPEN_SOURCES` idle ones kept) and a request → `media_event` →
`show` → `composite` → the shader.

**Playing.** Each display frame → `play_tick`: the frame comes from
`Player::position` (or the system clock without sound), due pictures go up in
`place_layers`, frames `LEAD_SECONDS` ahead are asked for, and `warm_up` opens
what comes after the next cut.

**Viewer full screen.** `ViewerFullScreen` → `fill_screen`: the docked viewer goes
into a window of its own (`Away` with `visiting`) over the screen, and
`put_back` returns it when left.

**Exporting.** `Export::start` → `make`, in stages at work at once, each a frame or
two behind the one before: `Gatherer` reads the clips, `grade_shots` changes their
colours, `Composer` lays the frame together, and this thread encodes it and mixes
the sound. The film is written as `<name>.exporting` and renamed when whole; room
for its index is kept at the front (`index_room`). To find what is slow: the
`export_part` example times some seconds of a project; `stills` draws frames to
compare two versions by.

**Stepping into a nested project.** `step_inside` puts the outer project on
`App.parents`; `step_out` saves a linked project's file, or folds an inside one
back in as one edit.

**An agent's request.** MCP client → `cannotcut-mcp` → `Live` (editor open) →
`app/control.rs` → `cannotcut_control::run` → `Host::apply`. With the editor
closed, `FileHost` does the same on the file.
