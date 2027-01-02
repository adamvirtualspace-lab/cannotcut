# Transition out

Written 2 January 2027, while editing Hamster Chef Devlog 12. Steps 1 to 4 were built
that day; "Built differently" at the end says what turned out otherwise. "Today" and "now" below
mean before. Line numbers are from the working tree of that day (after `0ed4bbe`, with uncommitted changes) and will move.

**In short:** a clip can come in over what is below it, but it cannot go out. Between two touching
clips nobody notices, because the next clip's way in is also the old one's way out. A caption,
overlay or shape on its own track has no next clip, so it can only vanish in one frame. Most of the
parts already exist: a way out is a way in played backwards, tied to the clip's other end.

## The problem

### What happens today

`Clip` has `transition_in: Option<Transition>` (`model.rs:369`) and no counterpart.
`Track::pictures_at` (`model.rs:775`) gives a clip a `Phase` only for its first `way.duration`
frames. After that it is `Phase::FULL` up to the last frame, then gone.

The clip before does get a "going" phase, but only when it touches the next one, and only for frames
after its own end, where it carries on beneath. That belongs to the next clip, not to the one leaving.

| Situation | Way in | Way out |
|---|---|---|
| Two touching clips on a track | yes | yes, through the next clip's way in |
| Caption on its own track | yes | **none** |
| Overlay, picture in picture, sticker, shape | yes | **none** |
| Clip followed by a gap | yes | **none** |
| Last clip of the film | yes | **none** |

### Seen in Devlog 12

"This teaser was 2 years ago" (frames 8 to 224, 60 fps) has a *Wipe from right* in. To get it out
again I looked at what the text animation "out" (*Fade by word*) does:

- frame 160: words and brown strip, as they should be
- frame 205: most words have faded, the strip is still there at full size
- frame 222: everything is gone at once

So the strip (the text's backdrop) stands empty and then pops off. The text animator moves words.
It does not move the clip.

### It is also confusing to use

`TimelinePanel::dress` (`timeline_panel.rs:1010`) decides where a dropped transition lands. Dropped
on the late half of a clip, it goes to the next touching clip:

```rust
next.filter(|_| late).or(clips.get(index))
```

With no next clip, it falls back to the same clip, as its way **in**. So dropping a wipe on the end
of a caption changes its beginning.

### Why the workarounds are not enough

| Workaround | Problem |
|---|---|
| Keyframe opacity or position | Two keys per clip, and no wipes, circles, blinds, blur or dips. Keys sit at frames of the **media**, not at the clip's edge, so trimming the end leaves them behind and the exit is cut off. |
| Text animation "out" | Words only. The backdrop stays. Nothing for videos, shapes or stickers. |
| Put an empty clip after it | Clutters the track, and has to be moved along with every edit. |

`feature-ideas.md`, decision 2, says: "Pictures and text can be faded with a transition or by
opacity." With a transition that is only true for fading **in**.

## Proposal

### Model

```rust
pub struct Clip {
    pub transition_in: Option<Transition>,
    /// How it goes out, over its last frames, off whatever is below it.
    pub transition_out: Option<Transition>,
}
```

Reuse `Transition` and `Recipe`, so all presets and the user's own ones work at once. `overlap` has
no meaning here and is always `false`: a crossfade stays the next clip's way in.

### How it looks: the way in, backwards

Use the **coming** phase (`.1`), with time reversed:

```rust
let left = clip.duration - offset;                 // 1 on the last frame
let t = left as f32 / (way.duration + 1) as f32;   // mirrors `progress`
let phase = way.recipe.phases(t).1;
```

Do **not** use the going phase (`.0`). It describes the picture underneath: for a dissolve, a wipe
or a slide it is `FULL`, so nothing would happen.

What follows from reversing:

- **Side.** `from: Left` reversed leaves **to** the left, for slides and for wipes. The recipe can
  stay as it is, but the panel has to say "Goes out: To the left" instead of "Comes in: From the left".
- **Ease.** It is mirrored too: what slowed down on arrival starts slowly when leaving.
- **Dip.** The clip goes to the colour by the middle and is then hidden, which shows what is below.
  For a film ending in black that is right. A dip to white ends with a hard change to what is below.

### Rules to settle

1. **A touching next clip with a way in wins.** Otherwise the clip wipes away before the cut, and then
   comes back beneath the next one for its "going" phase. Sound has this rule already: "A crossfade
   takes the place of the clip's own fade at that end" (`nest.rs`, `sounds`). Keep the setting and
   ignore it while they touch, so it returns when they are pulled apart.
2. **In and out on a short clip share the room**, as `Clip::fades` (`model.rs:550`) does for sound. Add
   a `ways()` beside it and use it everywhere. `Track::trim` does not shorten `transition_in` today, so
   the stored length can already be more than the clip's. Clamp when reading, not only when setting.
3. **Sound is left alone.** `fade_out` does that, and is set separately.

### File format

Keep it in the clip's own metadata, `metadata.cannotcut.transition_out`, as `{ recipe, duration }`.
Add `"transition_out": 0` to `clip` in `known()` (`rest.rs:37`). Compound clips copy that
list, so they are covered.

Do not write it as an OTIO `Transition.1` after the clip. `read_track` (`otio.rs:525`) gives any
transition to the clip **after** it, and drops it before a gap or at the end of a track. A build
without this feature would lose it, or turn it into the next clip's way in. In the metadata, `rest.rs`
makes such a build keep what it does not know and write it back, so nothing is lost: it just does not show. A clip with a way out
followed by one with a way in would also put two transitions in a row, which OTIO does not allow.

Trade-off: other OTIO programs will not see it. Nothing else in the file changes, and old files
read as before.

## Where to change it

### `cannotcut-timeline`

| Place | What |
|---|---|
| `model.rs` `Clip` | the field, and `ways()` |
| `model.rs:775` `pictures_at` | the heart of it: today it returns `FULL` as soon as the way in is over. Apply the way out there, unless rule 1 says no |
| `nest.rs:517` `picture_edges` | add `start + duration - out`, so warm-up and the viewer know that the picture changes there |
| `model.rs:638` `split_off` | the second part keeps the way out, the first loses it (as with `fade_out`) |
| `edit.rs:246` `SetTransition` | add `edge: Edge` (it exists, `edit.rs:518`), rather than a second edit |
| `edit.rs:841` `SetSpeed` | shorten it to the new length |
| `edit.rs:83` `most_crossed` | decide whether a way out limits a crossfade. With rule 1 it does not |
| `edit.rs:1489-1667` `lift`, `lift_all`, making a crossfade | clears and remakes the next clip's way in. The way out should come through untouched, so it works again once the clips are apart |
| `retime.rs:36` | rescale its length when the frame rate changes |
| `ripple.rs:216`, `:313` | shorten it. When time is taken out, only the piece with the clip's real end keeps it |
| `otio.rs`, `rest.rs` | write, read, `known()` |
| `edit.rs:638`, `:1080`, `otio.rs:656`, `:873`, `subtitles.rs:325` | places that build a `Clip` by hand |

The viewer and the export both get their pictures from `shots_at`, which goes through
`pictures_at`, so neither should need drawing code of its own. Check this: I read the path, I did not
build it.

### `cannotcut-app`

| Place | What |
|---|---|
| `panels.rs:2127` `transition_controls` | a second section, "Transition out". Worth making one function for both edges |
| `panels.rs:2059` `transition_list` | an In / Out switch at the top, so a click knows which one it sets |
| `timeline_panel.rs:1010` `dress` | late half and no touching next clip: give a way **out** |
| `timeline_panel.rs:1896` | the same light band, at the clip's end |
| `main.rs:3956`, `:4037`, `:4307`, `:5234`, `:5395` | choose, length, remove and recipe messages need the edge |

### `cannotcut-control` (MCP)

| Place | What |
|---|---|
| `change.rs:881` `set_transition` | `edge`: `"in"` (when left out) or `"out"`, so existing calls keep working |
| `read.rs:129`, `:175` | `transition_out` in `get_clip`, and in `has` |
| `tools.rs` | the description, and that a touching next clip's way in wins |

Build the app and `cannotcut-mcp.exe` together. An older MCP server would keep a way out in the file, but
its `render_frame` would not show it.

## Tests worth having

1. A way out at each of its frames equals the same way in at the mirrored frame, for every preset.
2. The last frame is nearly gone, and the frame before the way out starts is `Phase::FULL`.
3. A touching next clip with a way in: the way out is ignored. Pulled apart: it is back.
4. In plus out longer than the clip: shared, never both on one frame.
5. Split, trim, speed, frame rate and ripple: it stays at the end and never outgrows the clip.
6. Save and load keeps it, and a file without it reads as before.
7. Playback and export show the same frame inside a way out, also within a nested project.
8. By eye: a caption with a backdrop leaves **with** its backdrop.

## Found on the way, separate from this

Wipes and other shapes are measured across the **whole frame**, not across the clip's own box
(`Mask::seen`, `transition.rs`, goes by -1 to 1 of the frame). A caption half as wide as the frame is
therefore wiped in about half of the time set, with dead time before and after. Way in and way out both have
this. A "measured on the clip" setting in `Recipe` would fix it for both, but the viewer's shader
works the mask out the same way and has to change with it.

## Suggested order

1. Model, `pictures_at`, `picture_edges`, and tests 1 to 4. No UI needed: the `transition_film`
   example in `cannotcut-export` can show it.
2. Split, trim, speed, ripple, retime, file format, tests 5 and 6.
3. MCP `edge`. Small, and it makes step 1 easy to try on a real project.
4. Panel, list switch, dropping on the timeline, band.
5. Later, if wanted: masks measured on the clip's own box.

Steps 1 and 2 belong in one commit. A build that shows a way out but loses it on save or on split would be worse
than not having it.

## Built differently

- **Rule 1:** a next clip that is switched off does not come in, so then the way out is seen.
- **Rule 2:** a crossfade keeps its whole length, as the sound goes by it; the way out gets what is left.
- **Names:** played backwards, "Wipe from right" goes to the right and "Zoom in" shrinks. So under
  "Going out" the lists say "Wipe to right" and "Zoom out", and "Speed up" and "Slow down" change places.
  The MCP keeps the presets' own names, and `get_clip` says with `seen` whether the way out shows.
- **Dropping:** on the later half of a clip with nothing right after it, and not on its way in.
- **Still open:** step 5, shapes measured on the clip's own box.
