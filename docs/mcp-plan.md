# Plan: new MCP tools

Planned on 27 December 2026, added to on 29 December, when all of it was built; "Built
differently" at the end says what turned out otherwise.

How the MCP works now: tools are listed in `cannotcut-control/src/tools.rs`, carried out by
`cannotcut_control::run` on a `Host`, which is either the open editor (`app/src/control.rs`) or a
project file (`mcp/src/files.rs`). Each change is one `Edit`. Slow work, such as drawing a
frame, is handed back as a `Reply` and done off the UI thread.

## Build order

| # | Feature | Size | Needs |
|---|---|---|---|
| 1 | Keep unknown data on save | medium | |
| 2 | Batch edits | medium | |
| 3 | Save as next version | small | |
| 4 | In and out points on `add_media` | small | |
| 5 | Ripple all tracks | large | |
| 6 | Sound levels | medium | |
| 7 | Find silences, then "Tighten pauses" in the app | medium, then medium | 5 |
| 8 | Playhead control, and several frames in one look | small | |
| 9 | Blur a region | large | |
| 10 | Replace media | small | |

## 1. Keep unknown data on save

Cause: `otio.rs` takes `metadata.cannotcut` out as it reads (project, track, clip, media), and
writes back only the keys it knows. A shape's size, corners and the like sit in the title's
parameters, which `Title::from_value` reads the same way. So an older program drops what a newer
one added.

- Keep the keys not known at each level (`rest`) and write them back.
- Write a format number in the file. A program that meets a newer number still opens it, but does
  not save over it: it says to update, or saves under another name.
- When the MCP server and the open editor are of different versions, say so in `get_project`.
- Test: a file with made-up keys at every level comes back the same.
- Programs built before this still drop data. Both must be rebuilt once.

## 2. `batch`

`{ steps: [{ tool, args }], label?, dry_run? }`

- Runs on a copy first. If any step fails nothing changes, and the answer names the step and why.
- Applied as one `Edit::Many`: one undo, one redraw.
- A later step can use a clip an earlier one made: `"$1"` is the clip of step 1.
- Only edits: no opening, saving, exporting or undo inside.
- `dry_run` says what would happen.

## 3. `save_next_version`

- `film_v3.otio` becomes `film_v4.otio`; without a number, `film_v2.otio`.
- Takes the next number after the highest there is, and creates the file only if it does not
  exist, so nothing is written over.
- The editor carries on in the new file.

## 4. `add_media` with in and out

- `from` and `to`, in seconds of the file; or `from` and `duration`.
- The clip still has the rest of the file behind its edges, so it can be trimmed out again.
- Works with several calls in a `batch` for a rough cut.

## 5. `ripple_time`

`{ remove: [[from, to], ...] }` or `{ insert_at, frames }`, with `keep_tracks?: [..]` and
`fit?: "cut" | "speed"`

- A new `Edit::RippleTime`, for all tracks at once.
- Keyframes are kept in the clip's own media time, so on clips that move or are split they follow
  by themselves.
- Video and sound across a removed part: split, the part taken out, the rest closed up. This is
  `fit: "cut"`.
- `fit: "speed"`: pictures are not cut but play a little faster, so the same stretch of the file
  fits the shorter time. Without it, taking 500 pauses out of a voice gives 500 jump cuts.
  - One speed for the whole clip where that will do. Where it would put the picture too far from
    the voice (about 20 frames for footage, 8 for code and graphics), the clip is split and each
    part gets its own speed. The parts are kept long enough that none plays over about 1.3 times
    as fast as before.
  - Voice is always cut, never sped up. A clip's sound goes up in pitch with its speed, so say
    which sped-up clips can be heard.
  - The edit works out length and speed together. `Edit::SetSpeed` will not do, as it moves what
    follows on a magnetic track.
- Text and shapes across it: made shorter, not split, or their way in would play twice. Their
  keyframes after the cut move.
- Transitions and crossfades at the cut: kept where they still fit, shortened or dropped where not.
- Music stays whole by default: the song plays on without a cut, its end is trimmed to the new
  length, and its volume keyframes after a cut move with everything else. Those are kept in media
  time too, so as the song does not jump, they have to be moved; left alone, the places where it
  dips under the voice come at the wrong time.
- Which clips are music: those on a track marked as such, or given in the call (`music_tracks?`).
- `keep_tracks`: tracks left wholly as they are, keyframes and all.
- Several ranges in one call, worked from the last to the first.
- Test against: magnetic and free tracks, speed changes, crossfades, compound clips, and
  music with keyed volume.

## 6. `measure_sound`

`{ from?, to?, clip?, track?, every? }`

- Mixes the range with the same `Mixer` playing uses, without a sound card, off the UI thread.
- Gives the peak and loudness (LUFS, ITU-R BS.1770) of the range, how often it goes over 0 dB and
  where, and with `every` a value for each so many seconds.
- `track` or `clip` alone, to compare a voice with the music.

## 7. `find_silences`

`{ clip | track, quieter_than?, at_least?, leave? }`

- Gives each pause: start and length in frames, and its level.
- The threshold is worked out from the clip's own noise when left out.
- `leave` keeps a little of each pause at both ends, so words are not clipped.
- Loudness alone is not enough: a soft f, s, th or h is as quiet as a pause. Look at 2 to 10 kHz on
  its own as well, and draw a pause's ends in to where that band is down at the noise too.
- Only the pauses inside a sentence should go; those between sentences are wanted. So the list is
  to choose from, by the agent or by hand, and is not all cut at once. Good lengths to leave: 0.07 s
  between words, 0.16 s at a comma.
- The answer can go straight into `ripple_time`.
- In the app: "Tighten pauses" in the Audio tab, showing the pauses on the timeline before cutting.

## 8. `seek`, `play`, `pause`, `render_frames`

- `seek`, `play` and `pause` need the editor open.
- `render_frames`: several frames of a range as one picture with their times. An agent sees still
  pictures, not playback, so this is what shows it motion. Works without the editor too.

## 9. Blur a region

- A shape with a new fill: blur, or big pixels, of what is under it. Same size, corners, position
  and keyframes as shapes have, so it can follow something by keyframes.
- The viewer has to draw what is below first and then read it back, which its one pass does not do
  now. The export has the picture below at hand already.
- Blurred numbers can sometimes be worked out again. For IPs and passwords a solid shape is
  safest, which works today; pixels and blur need a strong least setting.

## 10. `replace_media`

`{ clip, path, from? }`

- Puts another file in a clip and keeps all else: place, length, speed, keyframes, transitions,
  look and volume. For a graphic that was rendered again, or a better take.
- `Edit::SetMedia` is there already (words and compound clips use it); this adds the file to the
  media list and names the clip after it.
- `from` starts somewhere else in the new file; left out, the clip starts where it did.
- A new file too short for the clip is refused, and the answer says by how many frames.
- Works in a `batch`, to swap many at once.

## Decided

1. Ripple: music is not cut. It plays on whole, with its volume keyframes moved and its end
   trimmed (see 5).
2. Next version: the editor carries on in the new file, so the old one is safe by itself.

## Built differently

- **5:** two edits, `Edit::RemoveTime` and `Edit::InsertTime`. All the ranges are worked out at
  once rather than one by one, so none moves another.
- **5:** a clip that is wholly in a removed part goes; markers move too.
- **9:** `add_shape` and `set_clip` take `fill` (color, blur, pixels) and `strength`. What is under
  the shape is averaged in squares of at least 3% of the frame's height, and a blur is drawn from
  those means alone. Such a shape goes on top of everything, not right above the main track, or it
  would hide no text or overlay.
- Also added: `save_frame`, `set_marker`, `get_chapters`, `paste_look`, `match_loudness`,
  `dip_music`, `get_subtitles`, `replace_words`, `import_captions`, `export_captions` and
  `stabilize`.
