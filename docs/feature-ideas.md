# Feature ideas for the editor

Written on 29 December 2026, after cutting two devlogs with cannotcut. All of it was built that
day; "Built differently" at the end says what turned out otherwise. "Now" below means before.
These are things an agent did by hand or with scripts that would be as useful as a button. What is
only for agents is in [mcp-plan.md](mcp-plan.md); numbers like "MCP 6" below are its sections.

## The list

Most useful first.

| # | Feature | Where | Size | Needs |
|---|---|---|---|---|
| 1 | Pitch control, with the pitch that undoes the speed | Audio tab | medium | MCP 1 |
| 2 | Subtitle panel | Right panel | medium | |
| 3 | Autosave, and save as next version | Menu | small | MCP 3 |
| 4 | Match loudness | Audio tab | medium | MCP 6 |
| 5 | Dip music under a voice | Audio tab | medium | MCP 7 |
| 6 | Take out or add time on every track | Timeline ruler | medium | MCP 5 |
| 7 | Replace file | Right-click on a clip | small | MCP 10 |
| 8 | Captions from and to `.srt` | Subtitle panel | medium | 2 |
| 9 | Fades on a clip's corners | Timeline | small | |
| 10 | Markers, and YouTube chapters | Timeline ruler | small | |
| 11 | Save this frame as a picture | Viewer | small | |
| 12 | Paste look | Right-click on a clip | small | |

Two more are in the MCP plan already with their place in the app: "Tighten pauses" (MCP 7) and a
blur shape (MCP 9).

1 needs MCP 1 because an older MCP server would drop the pitch from a file as it saves.

## 1. Pitch control, with the pitch that undoes the speed

Now: `resampled` in `cannotcut-audio/src/mixer.rs` plays a clip's sound faster by reading it
faster, so its pitch goes up with it. The Speed tab says so.

Why: 142 of the 153 main clips in the two devlogs have their speed changed. Most are silent, with
a voice over them, but any that is heard comes out higher or lower than it was.

```
 Pitch   [-------|-------]   0.0
 At 1.5x this sounds 7.0 higher.   [ Use -7.0 ]
```

- **Speed stays as it is:** it changes the pitch as now. There is no "Keep pitch" switch; the pitch
  is put right with the slider, wholly, partly or not at all.
- **Audio tab:** a "Pitch" slider from -24 to +24 semitones, with a typed value and a double-click
  back to 0. It works at any speed, 1x too, and comes on top of what the speed does.
- **The recommended pitch**, under the slider when the speed is not 1x: `-12 * log2(speed)`, shown
  to one decimal, with a button that sets it exactly.

  | Speed | Recommended |
  |---|---|
  | 0.5x | +12.0 |
  | 0.75x | +5.0 |
  | 1.25x | -3.9 |
  | 1.5x | -7.0 |
  | 2x | -12.0 |

- When the speed changes later, the pitch set is left alone, as it may be meant. The line shows the
  new number, and the button sets it.
- -24 to +24 puts right any speed from 0.25x to 4x. Clips go from 0.1x to 10x; past that range the
  line says it cannot be put right wholly.
- With several clips selected, the button gives each the pitch for its own speed.
- `Clip` gets `pitch: f32`, 0 in projects made before, which sound as they do now.
- In a compound clip speeds multiply and pitches add up, so `Sound` gets the sum.
- In the mixer: the sound is stretched in time without changing its pitch, then read faster or
  slower by `resampled` as now, which gives the pitch asked for. At pitch 0 it goes the way it does
  today, with no stretching.
- Playing and exporting use the same `Mixer`, so they sound the same.
- For the stretching:
  - Our own (WSOLA: short overlapping pieces, each placed where it fits the last one best). Small,
    needs nothing new, and is good for voice and game sound up to about 1.5 times.
  - Signalsmith Stretch (MIT, C++), better for music.
  - FFmpeg's `atempo`, but that needs its filter library, which we do not build with now.
  - Not Rubber Band: it is GPL, and cannotcut is MIT.
- It needs some sound from before the first sample wanted, as `Splitter` does with `LEAD`.
- A voice that ends up more than about 3 semitones from its own pitch sounds like a cartoon. That
  is fine as an effect. Large corrections can sound rough.
- MCP: `set_clip` gets `pitch`, and `get_clip` gives the recommended one.
- Test: a 440 Hz tone at 1.5x is 660 Hz at pitch 0 and 440 Hz at the recommended pitch; at 1x, 12
  semitones up is 880 Hz. In a compound clip the same holds for the speeds and pitches together.

## 2. Subtitle panel

```
 Subtitles   [ Captions v ]                    306 lines
 Find [ egomus        ]  Replace with [ EgoMoose      ]
 1 of 2   < >   [ Replace ] [ Replace all ]   Aa  "word"
 -------------------------------------------------------
   0   This is the game              0:01.2  ->  0:01.9
   1   I wanted to                   0:01.9  ->  0:02.4
 > 2   make                          0:02.4  ->  0:02.8
   3   a character that              0:03.0  ->  0:03.9
```

Now: each caption is a text clip, found by looking along the timeline and changed one at a time in
Details.

Why: the two devlogs have 980 captions, and at least seven were put right one by one. Names go wrong
the same way each time: speech to text wrote "EgoMoose" as "egomus" wherever it came up.

- **One line for each subtitle**, in the order they show: its number from 0, its words, and at the
  far right when it comes and when it goes. A plain list, not a table: no headings, no cells.
- The times are always there to see, not behind a click.
- **Which tracks:** one that is mostly text (say 5 text clips or more, and 8 in 10 of its clips).
  - Shapes do not count. They are titles too in the code (`Title::plate`), and a track of them
    would pass otherwise.
  - More than one track can fit. In both devlogs the labels are on a track of their own that is
    all text. So there is a list to pick from, with the track that has most lines picked at first.
  - Right-click a track: "Use as subtitles" or "Not subtitles", for when the guess is wrong.
- **Where:** a tab at the right, beside the clip's own tabs, there whenever such a track is, with
  or without a clip selected. Details shows its tabs only while a clip is selected now, so
  `details_title` changes for this.
- **Find and replace:**
  - Lines that match are lit, with "1 of 2" and arrows to go through them. "Match case" and
    "Whole word".
  - "Replace all" is one undo: an `Edit::Many` of `Edit::SetMedia` with `Media::with_title`, as
    `together.rs` does. Font, colour, place and animation stay.
  - It looks in the clip's words, not its name: a clip keeps its old name when its words change.
  - Most captions are only 1 to 3 words, so what is looked for is often spread over two or three
    lines. It should be found across lines and all of them lit. Replacing across lines puts as
    many new words in each line as it had, and what is over in the last.
- **While playing**, the line being shown is lit and the list follows it.
- Only the lines in view are drawn, so 700 of them stay quick.
- MCP: `get_subtitles` (number, words, start, end) and `replace_words`, on the same code.

## 3. Autosave, and save as next version

Now: *Menu* has New, Open, Recent and Save. There is no autosave and nothing to recover after a
crash.

Why: the devlogs' project folder ended up with 29 files, 17 of them backups made one by one.

- Autosave: every minute or so while there are changes, to a file of its own in the settings
  folder, never over the project. Off the UI thread.
- After a crash: "There is newer work from 14:32. Open it?"
- **Save as...**, and **Save as next version** (Ctrl+Shift+S): `film_v3.otio` becomes
  `film_v4.otio`, and the editor carries on in the new one.
- Keep the last 10 autosaves of a project, then drop the oldest.

## 4. Match loudness

Now: a level meter shows how loud it is while playing. Volume goes up to 400%, which is +12 dB.

Why: a second round of voice recordings was 16 to 27 dB quieter than the first. 400% was not
enough, so they were raised outside cannotcut.

- **Audio tab:** "Loudness: -31 LUFS", with "Match the track" (the usual loudness of the other
  clips on it) and "Set to..." a number.
- Works on several selected clips at once.
- Raising that much brings peaks over 0 dB, so it needs a limiter: one that turns down only the
  peaks. Then `MOST_VOLUME` can go up for it.
- In the export window: the whole film's loudness and highest peak. YouTube turns down what is
  louder than about -14 LUFS.

## 5. Dip music under a voice

Now: by hand, with volume keyframes.

Why: the two devlogs have 144 volume keyframes on their music, nearly all for this.

- Select the music, then choose the voice track, how loud under the voice (8% was used), how loud
  in the pauses, how long a pause has to be, and how long the change takes (half a second).
- It writes ordinary volume keyframes, so each can still be moved or taken out by hand.
- "Do it again" after the voice changed. Keyframes set by hand are left alone, so those it made
  have to be marked.

## 6. Take out or add time on every track

Now: ripple works on one track. Making room in the middle of a film means moving every track.

- Drag along the ruler to mark a range. Then "Take out this time" or "Add time here".
- All tracks follow, with keyframes, by the edit of MCP 5.
- A choice of "Cut the picture" or "Speed it up to fit".

## 7. Replace file

- Right-click a clip, "Replace file...": place, length, speed, keyframes, transitions and look
  stay. `Edit::SetMedia` is there already.
- The same for a file in the Media panel, for every clip that uses it.
- Also the way out when a file is missing.

## 8. Captions from and to `.srt`

Now: each caption is a text clip. The two devlogs have 980 of them.

- In the subtitle panel (2): "Import captions..." reads an `.srt` onto one track, as text clips in
  the look of the text clip selected, or the last one used.
- "Export captions..." writes a track's text clips as `.srt`, for YouTube's own captions.
- Writing down speech inside cannotcut would be large, and needs a model to download. Better left
  to other tools for now, as an `.srt` from any of them will do.

## 9. Fades on a clip's corners

Now: a fade is two volume keyframes. They are kept in the media's time, so after trimming the
clip's end the fade is no longer at the end.

- A small handle at each top corner of a sound clip, dragged inwards. Also as numbers in the
  Audio tab.
- `fade_in` and `fade_out` in frames, counted from the clip's edges, so they stay put when it is
  trimmed. They go on top of the volume and its keyframes.
- The same for pictures and text, fading in and out by opacity.

## 10. Markers, and YouTube chapters

- `M` puts a marker at the playhead; double-click it to name it. Clips snap to markers.
- "Copy as chapters" gives `0:00 Intro` lines to paste under a video, and says when YouTube would
  not take them: the first has to be at 0:00, there have to be three, each 10 seconds or longer.
- `.otio` has markers, and ours are passed through already (`Extras::markers`), so they can be
  kept there, for other editors to see too.
- They move along when time is taken out or added (6).

## 11. Save this frame as a picture

- A button by the viewer, and in its right-click menu: the frame at full canvas size as a PNG, or
  copied to paste elsewhere. For thumbnails.
- `cannotcut_export::still` draws it already; agents use it as `render_frame`.

## 12. Paste look

- After copying a clip, "Paste look..." on others: choose from transform, colour, style, speed,
  volume and text animation.
- Copying a clip already keeps all of these, so only the choosing is new.

## Better left to agents

- **Batch edits, several frames in one picture, dry runs:** these make up for an agent not seeing
  or feeling the app. You have undo and your eyes.
- **Keeping unknown data on save:** nothing to see. It should just work.

## Decided

1. Pitch: speed goes on changing it, and the Audio tab recommends the pitch that undoes that, with
   a button to set it. No "Keep pitch" switch (see 1).
2. Fades: on sound only at first. Pictures and text can be faded with a transition or by opacity.
3. Autosave: each minute there are changes, and the last 10 of a project are kept.
4. Subtitles: one click moves the playhead and selects the clip, a double-click changes the words.
5. Subtitles: numbers start at 0 in the list, and at 1 in an `.srt`, as its readers expect.

## Built differently

- **6:** a plain drag on the ruler still moves the playhead, so a range is marked with Shift held,
  or with `I` and `O` at the playhead. What to do with it is in the ruler's right-click menu.
- **6:** a track is music when its name says so, or a clip on it was dipped under a voice; or
  right-click its buttons, "Use as music".
- **10:** "Copy as chapters" is in the ruler's right-click menu.
