# Next round for cannotcut

Collected 2 January 2027, while editing Devlog 12. **All six are built** (2 January).

| # | What | From | Size |
|---|---|---|---|
| ~~1~~ | Emoji in colour (built) | Adam | medium |
| ~~2~~ | Transition out (built) | Adam | medium |
| ~~3~~ | Voice cleanup: softer P and S (built) | Adam | medium |
| ~~4~~ | Clips that stay with their picture (built) | Claude | large |
| ~~5~~ | Subtitles with the spoken word highlighted (built) | Claude | medium |
| ~~6~~ | Photos that come in at a useful length (built) | Claude | small |

Suggested order: ~~2~~, ~~1~~, ~~6~~, ~~3~~, ~~5~~, ~~4~~.

## Also built: a volume for each track

Hold a track's mute button for a slider from 0 to 200% (a typed number can go to 4000%). It goes on top of
each clip's own volume, in playback and in the film. `Track::volume`, `Edit::SetTrackVolume`, `hold_menu`.

## 1. Emoji in colour (built)

**Now:** an emoji typed in a text clip comes out as a white line drawing. Seen on "2 years later, the
game is nowhere to be seen 🤣" (0:04 to 0:07).

**Why:** Caveat has no emoji, so `glyph_for` (`cannotcut-export/src/title.rs`) finds a font that has
one. `ab_glyph` then gives only the glyph's outline, and `colored` fills the whole title with one colour.

**Wanted:** the emoji's own colours, with the words still in the title's colour.
- Draw the colour layers of the emoji font (Segoe UI Emoji keeps them in its `COLR` table). `ab_glyph`
  cannot; this needs another crate or a small reader of our own.
- `TitlePicture` already has colour for each 2x2 pixels, so its format can stay. Only `colored` assumes one.
- Shadow, outline and animators should work on emoji as on letters.
- Emoji made of several characters (skin tones, families, flags) need joining into one glyph.
- Test: a red heart is red in the viewer and in the export, and the words beside it stay white.

**Built differently:**
- `cannotcut-export/src/emoji.rs` reads the layers with `ttf-parser` and joins characters with `rustybuzz`;
  both were in the program already. It also draws gradients, which newer emoji fonts have.
- They are drawn about as high as a line, a little smaller than their font has them.
- A plain sign such as → or ✓ stays in the title's colour. A heart without the mark that asks for an emoji
  does too; the Windows emoji panel (Win + .) adds that mark.
- The emoji are the computer's own, so a film made on Windows 11 has Windows 11's. Windows has no flags: they
  come out as two letters.

## 2. Transition out (built)

**Now:** a clip has only a transition in. Two touching clips can cross dissolve, but a clip alone on top
of another can only vanish in one frame.

**Wanted:** fade, wipe and the rest at a clip's end too. The strip behind a caption has to leave with it:
today the words can fade out, but the strip stays and then pops off.

The full technical note is in [transition-out.md](transition-out.md).

## 3. Voice cleanup: softer P and S (built)

**Now:** the Audio tab has volume, pitch, loudness and a peak limiter. Nothing treats a voice's P and S.

**Measured in Devlog 12** (five of the voice files): the loudest S sounds are about as loud as the whole
voice around them (-0.1 to +1.5 dB), and there are 22 to 43 strong ones a minute.

**Wanted:** a "Voice" part in the Audio tab, with two sliders, both off at first:
- **Soften S:** turns down about 5 to 10 kHz, only in the moments an S is too loud (a de-esser).
- **Soften P:** turns down the thump under about 120 Hz, only when it jumps (a de-popper). A low voice also
  lives near there, so it must react to sudden thumps and not cut the bass all the time.
- A "hear only what is taken away" button, to set them by ear.
- In `Mixer`, so playing and exporting sound the same, and before the limiter.
- Works on several selected clips at once. MCP: two numbers on `set_clip`.
- A P that is already distorted in the recording cannot be fully repaired.

**Built:** `cannotcut-audio/src/soften.rs`, used by `Mixer` on a clip's sound as recorded, before pitch and speed.
- Soften S turns down everything above 5 kHz in that moment, not only up to 10 kHz: a voice's S goes higher.
- Both go by how loud the voice is in the second before, so a quiet recording needs no other setting.
- Tuned on Windows' two speaking voices, with thumps added. Not tried on the Devlog 12 files yet. At 50% the
  highs of an S come down about 3 to 6 dB, and an added thump 3 to 8 dB.

## 4. Clips that stay with their picture (built)

**Now:** tracks are independent. When a clip on the main track gets shorter, everything after it on that
track moves, and the voice, notes and overlays stay.

**Seen in Devlog 12:** a small trim near 5:57 moved all later pictures 71 frames (1.2 s) earlier. All 58
commit notes and 58 node counts then changed late, with nothing to warn about it.

**Wanted:** attach a clip to the one under it, so it moves along.
- Right-click: "Attach to the clip below" and "Detach". A small mark shows it.
- When an edit on a magnetic track would leave other tracks behind, say so, with "Move them too".
  This alone would have caught it, and is a good first step.

**Built, the first step:** the warning, with "Move them too" (`Timeline::left_behind` and `Edit::MoveAlong`, in
`cannotcut-timeline/src/along.rs`).
- After an edit that moves what follows on a magnetic track, a card says how far, and how many clips and
  markers on other tracks stayed. "Move them too" takes each along with the picture it starts over.
- Clips that began before the cut stay, such as music under it all. One with no room goes as far as it can, and
  that is said.
- Reordering clips says nothing, as the film is as long as before.
- MCP: answers have `left_behind`; `move_others` moves them in the same step.

**Built, attaching:** right-click a clip, "Attach to the clip below" or "Detach" (`Clip::attached`,
`Timeline::host_of` and `follow`). Two links of a chain before its name show it.
- It goes along with the clip it starts over at the time of each edit: on the main track, or where that has none
  there, the nearest below. So it can be moved by hand, and then belongs to what it is over there.
- It follows a clip that changes places too. With another clip in the way it goes to the nearest free place.
- On a magnetic track it does nothing: clips keep together there anyway.
- MCP: `attached` on `set_clip`; `get_clip` says what to.

## 5. Subtitles with the spoken word highlighted (built)

**Now:** a text clip has one colour. Devlog 12's look took 683 white lines plus 1,780 orange one-word
clips laid exactly on top. Changing a word means changing both.

**Wanted:** a "highlight" on a text clip: a colour, and when each word starts.
- One clip per line. The Subtitles tab edits it as now.
- Word times come from a captions file that has them, or are spread evenly over the line.

**Built:** `Title::highlight` (`cannotcut-timeline/src/highlight.rs`), drawn with the same letters in both colours.
- "Spoken word" in the Clip tab: on or off, and its colour. Works on several lines at once.
- Times come from WebVTT (`.vtt`) with times among the words, as YouTube's own captions have, or from Whisper's
  `.srt` with `--highlight_words`. Else the words share the line, longer ones more of it.
- Changing a word keeps the times of the others. Cutting a line or changing the film's rate keeps them too.
- MCP: `highlight` and `word_starts` on `add_text` and `set_clip`.
- An exported `.srt` has the lines but not the word times. Old projects with a clip a word are not converted.

## 6. Photos that come in at a useful length (built)

**Now:** a PNG can be added, but it is 2 frames long. For the cafe photos I turned each one into a video first.

**Wanted:** photos come in at 5 seconds and can be made as long as you like.

**Built:** a photo is media without an end (`Media::is_photo`, by the file's ending: PNG, JPEG, WebP, BMP,
TIFF).
- It can be made longer at either end. Photos in older projects can too, but keep the length they had.
- The frame rate and the film's shape come from the first video, not from a photo before it.
- Seeking in a one-picture file can go past the picture: exports drew black, and the viewer showed no large
  JPEG. Such a file is opened anew instead (`is_one_picture`).
- JPEGs a phone kept sideways are turned upright (`cannotcut-media/src/turned.rs`).
- HEIC (iPhone) and AVIF are not offered: not tried.
