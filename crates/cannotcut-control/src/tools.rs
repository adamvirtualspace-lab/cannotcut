//! The tools offered, as MCP lists them: names, what they do, and their arguments.

use std::sync::LazyLock;

use serde_json::{Value, json};

/// Every tool, as MCP's `tools/list` gives them.
pub fn tools() -> &'static Value {
    static TOOLS: LazyLock<Value> = LazyLock::new(build);
    &TOOLS
}

/// Refuses a tool there is not, and arguments it does not take.
pub fn check(tool: &str, args: &Value) -> Result<(), String> {
    let found = tools()
        .as_array()
        .and_then(|tools| tools.iter().find(|one| one["name"] == tool))
        .ok_or_else(|| format!("there is no tool \"{tool}\""))?;
    let empty = serde_json::Map::new();
    let properties = found["inputSchema"]["properties"].as_object().unwrap_or(&empty);
    for key in args.as_object().into_iter().flat_map(|args| args.keys()) {
        if !properties.contains_key(key) {
            let known: Vec<&str> = properties.keys().map(String::as_str).collect();
            return Err(format!(
                "{tool} takes no \"{key}\"; it takes {}",
                if known.is_empty() { "nothing".to_string() } else { known.join(", ") }
            ));
        }
    }
    for needed in found["inputSchema"]["required"].as_array().into_iter().flatten() {
        let needed = needed.as_str().unwrap_or_default();
        if args.get(needed).is_none_or(Value::is_null) {
            return Err(format!("{tool} needs \"{needed}\""));
        }
    }
    Ok(())
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
    })
}

fn int(about: &str) -> Value {
    json!({ "type": "integer", "description": about })
}

fn number(about: &str) -> Value {
    json!({ "type": "number", "description": about })
}

fn text(about: &str) -> Value {
    json!({ "type": "string", "description": about })
}

fn flag(about: &str) -> Value {
    json!({ "type": "boolean", "description": about })
}

fn one_of(words: &[&str], about: &str) -> Value {
    json!({ "type": "string", "enum": words, "description": about })
}

fn object(about: &str) -> Value {
    json!({ "type": "object", "description": about })
}

fn others() -> Value {
    flag("When this moves what follows on a magnetic track, move the clips and markers other tracks have over it along, as part of the same step. Without it the answer says what was left behind")
}

fn clip() -> Value {
    int("The clip's number, from get_project")
}

fn build() -> Value {
    Value::Array(vec![
        tool(
            "get_project",
            "Shows the project open in cannotcut: its frame rate, length, and every track and clip (each clip's number, start and end frame, what it plays). Start here. Also says whether cannotcut's window is being edited live or a project file directly, and whether there is unsaved work.",
            json!({}),
            &[],
        ),
        tool(
            "get_clip",
            "Shows everything about one clip: transform, colour grade, shadows and lines, text and its animation, transition, speed, volume and keyframes.",
            json!({ "clip": clip() }),
            &["clip"],
        ),
        tool(
            "list_options",
            "Lists what can be set and the ranges: transform numbers, colour sliders, wheels and curves, shadow and line settings, fonts and text animation presets, transition presets and recipes, and the names keyframes go by.",
            json!({ "topic": one_of(&["all", "transform", "colour", "style", "text", "fonts", "transitions"], "Only this part; all when left out. fonts (the faces installed on this computer) only when asked for by name") }),
            &[],
        ),
        tool(
            "media_info",
            "Reads a video, photo or sound file without adding it: its size, frame rate, number of frames, length and whether it has sound.",
            json!({ "path": text("The file's full path") }),
            &["path"],
        ),
        tool(
            "render_frame",
            "Draws a frame of the project as the exported film would show it, and gives it as a picture to look at: use it to check an edit.",
            json!({
                "frame": int("The frame to draw; the playhead's (or 0) when left out"),
                "size": int("The picture's longest side in pixels, 64 to 1920; 960 when left out"),
            }),
            &[],
        ),
        tool(
            "add_media",
            "Adds a video, photo or sound file as a clip: all of it, or the part given in seconds of the file (the rest stays behind its edges, so it can be trimmed out again). A video goes on the main track (0) at its end unless told otherwise, and the first one in an empty project sets the project's frame rate. A photo lasts 5 seconds unless \"duration\" says otherwise, and can be trimmed as long as wanted. A file with sound alone (wav, mp3, m4a, or an mp4 without pictures) goes on an audio track: the lowest, or a new one. Gives the new clip's number.",
            json!({
                "move_others": others(),
                "path": text("The file's full path (or one relative to the project's file)"),
                "from": number("Where in the file to start, in seconds; its beginning when left out"),
                "to": number("Where in the file to end, in seconds; its end when left out"),
                "duration": number("In place of \"to\": how many seconds of it"),
                "track": int("The track to put it on; 0, the main track, when left out"),
                "at": int("The frame it starts at; the end of the track when left out"),
                "mode": one_of(&["insert", "overwrite"], "insert pushes what is there later; overwrite cuts it away. Insert on magnetic tracks, overwrite on others, when left out"),
            }),
            &["path"],
        ),
        tool(
            "render_frames",
            "Draws several frames of a range, evenly spread, as one picture with their times under them: use it to see how something moves, or to look over a stretch of the film.",
            json!({
                "from": int("The first frame; 0 when left out"),
                "to": int("The last frame; the film's last when left out"),
                "count": int("How many, 1 to 30; 9 when left out"),
                "size": int("The whole picture's longest side in pixels, 64 to 1920; 1600 when left out"),
            }),
            &[],
        ),
        tool(
            "batch",
            "Makes many changes at once, as one undo step: use it for more than two or three edits. Tried on a copy first: if a step fails nothing changes, and the answer says which and why. In \"clip\" and \"clips\", \"$1\" stands for the clip step 1 made. Takes the tools that change the project; not saving, opening, exporting or undo.",
            json!({
                "steps": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": { "tool": { "type": "string" }, "args": { "type": "object" } },
                        "required": ["tool"],
                    },
                    "description": "The tools to run in order, such as [{\"tool\": \"add_text\", \"args\": {\"text\": \"Hi\"}}, {\"tool\": \"set_transform\", \"args\": {\"clip\": \"$1\", \"y\": 0.3}}]",
                },
                "label": text("What the undo menu calls it"),
                "dry_run": flag("Only say what would happen"),
            }),
            &["steps"],
        ),
        tool(
            "replace_media",
            "Puts another file in a clip and keeps all else: its place, length, speed, keyframes, transitions, look and volume. For a graphic rendered again, or a better take. Refused when the new file is too short.",
            json!({
                "clip": clip(),
                "path": text("The new file's full path (or one relative to the project's file)"),
                "from": number("Where in the new file to start, in seconds; where the clip started in the old one when left out"),
                "everywhere": flag("In every clip that plays the same file, and in the media list"),
            }),
            &["clip", "path"],
        ),
        tool(
            "get_subtitles",
            "Lists the subtitles in order: each line's number, clip, start and end frame, and words. Tracks that are mostly text clips count as subtitles, unless set_track says otherwise.",
            json!({
                "track": int("Only this track"),
                "from": int("Only from this frame"),
                "to": int("Only up to this frame"),
                "find": text("Only lines with these words, also where they run on over the end of a line"),
                "match_case": flag("Tell capitals apart when finding"),
                "whole_word": flag("Find whole words only"),
            }),
            &[],
        ),
        tool(
            "replace_words",
            "Replaces words in all the subtitles at once, also where they run on from one line to the next: each line then gets as many of the new words as it had, the last one what is over. Looks and times stay. Good for a name the captions got wrong.",
            json!({
                "find": text("The words to look for"),
                "with": text("The words to put there; \"\" takes them away"),
                "track": int("Only on this track"),
                "match_case": flag("Tell capitals apart"),
                "whole_word": flag("Whole words only"),
            }),
            &["find", "with"],
        ),
        tool(
            "import_captions",
            "Puts an .srt or .vtt file's captions on a new track on top, as text clips. Where the file says when each word is spoken (WebVTT with times among the words, or Whisper's .srt with highlighted words), each line lights up its words.",
            json!({
                "path": text("The .srt or .vtt file"),
                "like": int("A text clip's number, whose font, size, colour, look and place they take"),
            }),
            &["path"],
        ),
        tool(
            "export_captions",
            "Writes the subtitles to an .srt file, such as for uploading to YouTube.",
            json!({
                "path": text("The .srt file to write; one that exists is written over"),
                "track": int("The track; the one with the most lines when left out"),
            }),
            &["path"],
        ),
        tool(
            "ripple_time",
            "Takes stretches of time out of the film, or puts some in, on every track at once: all that follows moves along, with keyframes and markers. Clips over a cut are split; text and shapes get shorter; music plays on whole and ends sooner, its volume keyframes moved. find_silences gives stretches to take out. Many can go in one call.",
            json!({
                "remove": { "type": "array", "items": { "type": ["array", "null"], "items": { "type": "integer" } }, "description": "The stretches to take out as [from, to] in frames of the film as it is now, such as [[120, 131], [300, 340]]" },
                "insert_at": int("In place of \"remove\": the frame to put time in at"),
                "frames": int("How much time to put in there"),
                "fit": one_of(&["cut", "speed"], "What clips on video tracks do over a cut: \"cut\" (when left out) takes the part out of them; \"speed\" plays them a little faster, up to 1.3 times, so that nothing jumps"),
                "drift": int("With fit speed: how many frames a picture may be away from the sound it belongs to; 20 when left out, 8 suits code and graphics"),
                "keep_tracks": { "type": "array", "items": { "type": "integer" }, "description": "Tracks left wholly as they are" },
                "music_tracks": { "type": "array", "items": { "type": "integer" }, "description": "Tracks to mark as music, which is not cut; those named for it are known already" },
            }),
            &[],
        ),
        tool(
            "set_marker",
            "Puts a named marker on the timeline, renames or moves the one there, or takes it away. get_project lists them.",
            json!({
                "frame": int("The frame the marker is to be at, or is at"),
                "name": text("Its name, such as a chapter's"),
                "to": int("Move it to this frame"),
                "remove": flag("Take it away"),
            }),
            &["frame"],
        ),
        tool(
            "get_chapters",
            "The markers as chapter lines to paste under a YouTube video (0:00 Intro), and why YouTube would not take them, if so.",
            json!({}),
            &[],
        ),
        tool(
            "paste_look",
            "Gives clips parts of what another clip has, with their keyframes, and leaves the rest of them alone.",
            json!({
                "from": int("The number of the clip to take it from"),
                "clips": { "type": "array", "items": { "type": "integer" }, "description": "The numbers of the clips to give it to" },
                "parts": { "type": "array", "items": { "type": "string", "enum": ["transform", "colour", "style", "speed", "volume", "text_animation"] }, "description": "What to give them" },
            }),
            &["from", "clips", "parts"],
        ),
        tool(
            "save_frame",
            "Saves a frame of the film at full size as a PNG file, for a thumbnail say.",
            json!({
                "path": text("The .png file to write; one that exists is written over"),
                "frame": int("The frame; the playhead's (or 0) when left out"),
            }),
            &["path"],
        ),
        tool(
            "measure_sound",
            "Listens to a range, all of it or one track or clip alone: how loud it is in LUFS, its highest peak in dB, and where it goes over 0 dB, which breaks up. Films on YouTube are played at -14 LUFS at most. Use it to compare a voice with the music, or to check the film before exporting.",
            json!({
                "from": int("The first frame; the clip's or film's first when left out"),
                "to": int("The frame to stop before; the end when left out"),
                "clip": int("Only this clip"),
                "track": int("Only this track, heard even if muted"),
                "every": number("Also the loudness of each stretch this many seconds long"),
            }),
            &[],
        ),
        tool(
            "match_loudness",
            "Makes clips as loud as given, or as the other clips on their track usually are, by their volume (all keyframes alike where it has them). Where that would break up, their peaks are limited.",
            json!({
                "clips": { "type": "array", "items": { "type": "integer" }, "description": "The clips' numbers" },
                "lufs": number("How loud, -60 to -5, such as -16 for a voice; as the rest of their track when left out"),
            }),
            &["clips"],
        ),
        tool(
            "find_silences",
            "Finds the pauses where nobody speaks, in a clip or on a track, with their start, end and level. \"remove\" is what can go of each once a little is left, to be handed to ripple_time. Not all should go: those between sentences are wanted. Soft sounds (f, s, th, h) are not taken for pauses.",
            json!({
                "clip": int("In this clip"),
                "track": int("On this track"),
                "from": int("Only from this frame"),
                "to": int("Only up to this frame"),
                "quieter_than": number("In dB, such as -45; worked out from the noise when left out"),
                "at_least": number("Seconds a pause has to last; 0.25 when left out"),
                "leave": number("Seconds left of each pause; 0.12 when left out. 0.07 suits between words, 0.16 at a comma"),
            }),
            &[],
        ),
        tool(
            "dip_music",
            "Turns music down wherever somebody speaks on another track, by volume keyframes. Done again after the voice changed, its own keyframes make way and those put by hand stay.",
            json!({
                "clip": clip(),
                "voice_track": int("The track the voice is on"),
                "under": number("The music's volume while somebody speaks; 0.08 when left out"),
                "between": number("Its volume while nobody does; 0.3 when left out"),
                "pause": number("Seconds nobody has to speak for it to come up; 1.5 when left out"),
                "change": number("Seconds going down or up takes; 0.5 when left out"),
                "remove": flag("Only take away the keyframes made before"),
            }),
            &["clip"],
        ),
        tool(
            "stabilize",
            "Takes the shake out of handheld video clips, enlarging the picture a little to hide its moving edges. How the camera moved is measured first, about a second for each second of 4K; when that takes longer than 45 seconds the answer says \"measuring\" and nothing has changed yet: call again with the same arguments. Afterwards settings change at once. What is left out stays as it is on a clip already stabilized. Not for a batch.",
            json!({
                "clips": json!({ "type": "array", "items": { "type": "integer" }, "description": "The clips' numbers, such as [3, 7]" }),
                "position": flag("Smooth moving across and up; true to begin with. Any of position, rotation and warp go together, one at least"),
                "rotation": flag("Smooth tilting; true to begin with"),
                "warp": flag("Smooth changes of size, and bend parts of the picture by themselves; true to begin with. Turn it off if things look like jelly"),
                "smoothness": number("Seconds the camera's movement is smoothed over, 0.1 to 5; 1 to begin with"),
                "most_zoom": number("How many times the picture is enlarged at most, 1.02 to 2; 1.25 to begin with. Too little leaves some shake"),
                "hold_still": flag("As if on a tripod, for pictures not meant to move"),
                "off": flag("Put the shake back"),
            }),
            &["clips"],
        ),
        tool("seek", "Moves the playhead in cannotcut's window.", json!({ "frame": int("The frame to go to") }), &["frame"]),
        tool(
            "play",
            "Plays the film in cannotcut's window, for the user to see and hear.",
            json!({ "from": int("The frame to play from; the playhead's when left out") }),
            &[],
        ),
        tool("pause", "Stops playing in cannotcut's window.", json!({}), &[]),
        tool(
            "add_shape",
            "Adds a box, its corners as round as wanted, in one colour, or blurring what is under it: to cover something in the picture, or as a background. Unless told which track, one in a colour goes right above the main track, so under text; one that blurs, on top of everything. Place it with set_transform. Gives the new clip's number.",
            json!({
                "width": number("Share of the frame's width, 0.005 to 1; 0.5 when left out"),
                "height": number("Share of the frame's height, 0.005 to 1; 0.3 when left out"),
                "fill": one_of(&["color", "blur", "pixels"], "A shape's: its colour (as it starts), or it hides what is under it, blurred or in big pixels. For a password or an address its colour is safest"),
                "strength": number("For fill blur and pixels: 0.03 to 0.2, how large a detail is gone, as a share of the frame's height; 0.05 to begin with"),
                "round": number("How round all its corners are: 0 square, 1 as round as goes"),
                "round_top_left": number("This corner alone, 0 to 1"),
                "round_top_right": number("This corner alone, 0 to 1"),
                "round_bottom_right": number("This corner alone, 0 to 1"),
                "round_bottom_left": number("This corner alone, 0 to 1"),
                "color": text("\"#rrggbb\" or \"#rrggbbaa\"; white when left out"),
                "at": int("The frame it starts at; the playhead's (or 0) when left out"),
                "duration": int("Its length in frames; 3 seconds when left out"),
                "track": int("The track to put it on"),
            }),
            &[],
        ),
        tool(
            "add_text",
            "Adds a text clip, above the main track on the first video track with room (a new track if none) unless told which. Gives the new clip's number.",
            json!({
                "text": text("The words; long lines wrap by themselves, and new lines make more lines"),
                "at": int("The frame it starts at; the playhead's (or 0) when left out"),
                "duration": int("Its length in frames; 3 seconds when left out"),
                "track": int("The track to put it on"),
                "font": text("oswald, antonio or anton_sc (shipped), or the name of a face installed on this computer, as list_options with topic \"fonts\" gives it"),
                "size": number("A line's height as a share of the frame's height, 0.02 to 0.5; 0.12 when left out"),
                "color": text("\"#rrggbb\" or \"#rrggbbaa\"; white when left out"),
                "highlight": text("Lights up each word as it is spoken, in this colour: \"#rrggbb\"; or \"on\", \"off\". One clip does a whole caption line"),
                "word_starts": { "type": "array", "items": { "type": "integer" }, "description": "When each word of the text is spoken, in frames from the clip's start, one for each word; [] has them share the clip's time by their length, as they do when nothing is said" },
                "wrap": number("The width its lines are kept within, as a share of the frame's width, 0.1 to 1; 0.85 when left out, 0 for lines as they are written"),
            }),
            &["text"],
        ),
        tool(
            "add_track",
            "Adds an empty track. Higher tracks cover lower ones.",
            json!({
                "kind": one_of(&["video", "audio"], "video when left out"),
                "index": int("Where in the stack, 0 the bottom; on top when left out"),
                "name": text("Its name"),
            }),
            &[],
        ),
        tool(
            "remove_track",
            "Takes a track away, with its clips.",
            json!({ "track": int("The track's index") }),
            &["track"],
        ),
        tool(
            "move_track",
            "Moves a track with its clips up or down the stack. Higher tracks cover lower ones.",
            json!({
                "track": int("The track's index"),
                "to": int("The index it is to have, 0 the bottom"),
            }),
            &["track", "to"],
        ),
        tool(
            "set_track",
            "Mutes a track's sound or lets it be heard, sets how loud the whole track is, hides its pictures or shows them, makes it magnetic (clips close up around edits) or free, or says whether it holds the subtitles.",
            json!({
                "track": int("The track's index"),
                "muted": flag("Silence its sound"),
                "volume": number("How loud all its sound is, on top of each clip's own volume: 1 as it is, 0.5 half, 0 silent, up to 40"),
                "hidden": flag("Leave its pictures out of the film; its sound stays"),
                "magnetic": flag("Clips keep together"),
                "subtitles": flag("Whether its text clips are the subtitles; worked out when never said"),
            }),
            &["track"],
        ),
        tool(
            "move_clip",
            "Moves a clip to another frame or track. \"at\" counts as if the clip had already been taken out.",
            json!({
                "move_others": others(),
                "clip": clip(),
                "at": int("The frame it should start at"),
                "track": int("The track to move it to; its own when left out"),
                "mode": one_of(&["insert", "overwrite"], "As add_media"),
                "ripple": flag("Close the gap it leaves; true on magnetic tracks when left out"),
            }),
            &["clip", "at"],
        ),
        tool(
            "trim_clip",
            "Moves a clip's start or end edge by some frames: positive later, negative earlier. Moving the start later or the end earlier makes it shorter.",
            json!({
                "move_others": others(),
                "clip": clip(),
                "edge": one_of(&["start", "end"], "Which edge"),
                "frames": int("How far, positive later"),
                "ripple": flag("Move what follows along; true on magnetic tracks when left out"),
            }),
            &["clip", "edge", "frames"],
        ),
        tool(
            "split_clip",
            "Cuts a clip in two at a frame. Gives the second half's number.",
            json!({ "clip": clip(), "at": int("The frame the second half starts at") }),
            &["clip", "at"],
        ),
        tool(
            "delete_clips",
            "Takes clips off the timeline.",
            json!({
                "move_others": others(),
                "clips": { "type": "array", "items": { "type": "integer" }, "description": "The clips' numbers" },
                "ripple": flag("Close the gaps; true on magnetic tracks when left out"),
            }),
            &["clips"],
        ),
        tool(
            "set_clip",
            "Changes a clip's volume, speed, pitch or fades, whether a video with an alpha channel (a MOV with alpha, say) is see-through there, or a text clip's words, font, size, colour and wrapping.",
            json!({
                "move_others": others(),
                "clip": clip(),
                "volume": number("0 silent, 1 as recorded, 2 twice as loud, up to 40. To change it over the clip (fades, music under talk) use set_keyframe with property \"volume\""),
                "vocals": one_of(&["keep", "remove", "only"], "Takes the singing out of a song, or leaves it alone. Works on stereo music with the voice in the middle; a mono recording is all taken for voice"),
                "speed": number("0.1 to 10: 2 twice as fast. The clip gets shorter or longer to match"),
                "pitch": number("Semitones its sound is raised, or lowered below 0, -24 to 24, on top of what its speed does to it. get_clip gives recommended_pitch, which undoes the speed's"),
                "fade_in": int("Frames its sound comes up over, from its start; stays at the edge when trimmed"),
                "fade_out": int("Frames its sound goes down over, to its end"),
                "soften_s": number("Softens a voice's harsh S sounds, only in the moments they stick out: 0 off, 0.5 a good start, 1 the most"),
                "soften_p": number("Softens the thump of a voice's P sounds the same way: 0 off, 0.5 a good start, 1 the most"),
                "attached": flag("Have it go along with the clip it starts over (on the main track, or else the nearest below), wherever later edits take that: for notes, captions and overlays that belong to a picture. false leaves it on its own"),
                "limit_peaks": flag("Turn down only the moments that would be too loud, for a quiet recording raised a lot"),
                "transparency": flag("For a video with an alpha channel: true lets what it leaves see-through show what is under it (as it starts), false shows all of its picture"),
                "text": text("A text clip's words"),
                "width": number("A shape's, as a share of the frame's, 0.005 to 1"),
                "height": number("A shape's, as a share of the frame's, 0.005 to 1"),
                "fill": one_of(&["color", "blur", "pixels"], "A shape's: its colour (as it starts), or it hides what is under it, blurred or in big pixels. For a password or an address its colour is safest"),
                "strength": number("For fill blur and pixels: 0.03 to 0.2, how large a detail is gone, as a share of the frame's height; 0.05 to begin with"),
                "round": number("How round all its corners are: 0 square, 1 as round as goes"),
                "round_top_left": number("This corner alone, 0 to 1"),
                "round_top_right": number("This corner alone, 0 to 1"),
                "round_bottom_right": number("This corner alone, 0 to 1"),
                "round_bottom_left": number("This corner alone, 0 to 1"),
                "font": text("oswald, antonio or anton_sc (shipped), or the name of a face installed on this computer, as list_options with topic \"fonts\" gives it"),
                "size": number("0.02 to 0.5"),
                "color": text("\"#rrggbb\" or \"#rrggbbaa\""),
                "highlight": text("Lights up each word as it is spoken, in this colour: \"#rrggbb\"; or \"on\", \"off\". One clip does a whole caption line"),
                "word_starts": { "type": "array", "items": { "type": "integer" }, "description": "When each word of the text is spoken, in frames from the clip's start, one for each word; [] has them share the clip's time by their length, as they do when nothing is said" },
                "wrap": number("A text clip's width to wrap within, 0.1 to 1 of the frame's; 0 for lines as they are written"),
            }),
            &["clip"],
        ),
        tool(
            "set_transform",
            "Places a clip's picture in the frame: move, scale, rotate, skew and fade it. Give only what changes. Numbers with keyframes go by them instead: use set_keyframe for those.",
            json!({
                "clip": clip(),
                "x": number("Moves right, as a share of the frame's width (0 centred, 0.5 half a frame right)"),
                "y": number("Moves down, as a share of the frame's height"),
                "scale": number("Width and height both: 1 fitted to the frame, 0.5 half"),
                "scale_x": number("Width"),
                "scale_y": number("Height"),
                "rotation": number("Degrees clockwise"),
                "skew_x": number("Degrees the sides lean"),
                "skew_y": number("Degrees the top and bottom lean"),
                "opacity": number("0 to 1"),
                "reset": flag("Start from fitted and centred"),
            }),
            &["clip"],
        ),
        tool(
            "set_grade",
            "Colour-grades a clip: exposure, contrast, saturation, tones, hue, HSL per colour band, blur, sharpen, vignette (sliders by key: list_options topic colour lists them), lift/gamma/gain wheels and RGB curves. Give only what changes.",
            json!({
                "clip": clip(),
                "settings": object("Sliders by key, such as {\"exposure\": 0.5, \"saturation\": 1.2}"),
                "wheels": object("Any of lift, gamma, gain as [x, y] in the unit circle, towards the hue to push"),
                "curves": object("Any of master, red, green, blue as up to 8 [x, y] points from 0 to 1 (ends at x 0 and 1 are added when missing), such as [[0,0],[0.25,0.2],[0.75,0.8],[1,1]]"),
                "reset": flag("Start from no grade, taking away the colour keyframes too"),
            }),
            &["clip"],
        ),
        tool(
            "set_style",
            "Gives a clip (or text) a drop shadow, outline, inner line or inner shadow, and text a backdrop: a box behind the words that fits itself to them, so no shape has to be made for it. Give only what changes in each part; a part given is turned on unless \"on\": false. Parts: shadow and inner_shadow {on, color [r,g,b], opacity, distance, radius, blur, angle, aim}, outline and inner_line {on, color, opacity, width}, backdrop {on, color, opacity, side, top, round} with side and top in heights of a line. Distances are shares of the frame's height (0.02 is small); aim \"light\" follows the project's light angle, \"own\" uses angle, {\"clip\": n} copies clip n's direction.",
            json!({
                "clip": clip(),
                "shadow": object("Drop shadow"),
                "outline": object("Line round the outside"),
                "inner_line": object("Line just inside the edge"),
                "inner_shadow": object("Shadow inside the edge"),
                "backdrop": object("Box behind the words of a text clip"),
                "reset": flag("Start from none"),
            }),
            &["clip"],
        ),
        tool(
            "set_text_animation",
            "Animates a text clip per character, word or line: an in animator (coming in), out (going out) and loop (while shown). Pick a preset (list_options topic text) and/or set the animator's numbers: unit, order, curve, duration (seconds), overlap, move_x, move_y, scale, rotation, opacity, blur.",
            json!({
                "clip": clip(),
                "slot": one_of(&["in", "out", "loop"], "Which animator"),
                "preset": text("A preset's name, such as Typewriter"),
                "animator": object("Numbers and words to set, over the preset or the animator there, such as {\"unit\": \"word\", \"duration\": 0.8}"),
                "remove": flag("Take this animator away"),
            }),
            &["clip", "slot"],
        ),
        tool(
            "set_transition",
            "Gives a clip a transition in from the clip before it on its track, or with edge \"out\" a way out at its end, off what is below it (or takes either away). A way out is the preset played backwards: \"Wipe from right\" goes out to the right. Use it for captions, overlays and clips with nothing right after them: when the clip that touches its end has a transition in, that one is seen instead. Pick a preset (list_options topic transitions) and/or a recipe; the duration is in frames.",
            json!({
                "clip": clip(),
                "preset": text("A preset's name, such as \"Cross dissolve\""),
                "recipe": object("Recipe fields to set: motion, shape, from, softness, dissolve, dip, flash, blur, ease"),
                "duration": int("Its length in frames; 1 second when left out"),
                "edge": one_of(&["in", "out"], "Which end of the clip; in when left out"),
                "remove": flag("Take the transition at that edge away"),
            }),
            &["clip"],
        ),
        tool(
            "set_keyframe",
            "Puts a keyframe on a clip's number at a frame; between keyframes the number moves smoothly. Names: transform.<x|y|scale_x|scale_y|rotation|skew_x|skew_y|opacity>, style.<shadow_opacity|shadow_distance|...>, colour.<slider key>, text.<in|out|loop>_<number>, volume (0 to 40). Once a number has keyframes it goes by them.",
            json!({
                "clip": clip(),
                "property": text("Such as transform.x or colour.exposure"),
                "frame": int("A frame of the project, within the clip"),
                "value": number("The value there"),
            }),
            &["clip", "property", "frame", "value"],
        ),
        tool(
            "remove_keyframe",
            "Takes away a keyframe of a clip's number, or all of them. When the last goes, the number keeps the value it had there.",
            json!({
                "clip": clip(),
                "property": text("As set_keyframe"),
                "frame": int("The keyframe's frame"),
                "all": flag("Take all of this number's keyframes away"),
            }),
            &["clip", "property"],
        ),
        tool(
            "set_canvas",
            "Sets the film's width and height, such as 1080 by 1920 for a portrait film, whatever shape its clips are. Clips are fitted inside; scale one up with set_transform to fill it (a 16:9 clip fills a 9:16 canvas at scale 3.16) and move it with x and y to choose what is seen. Scaled-up clips are read at the size they are seen, so they stay sharp.",
            json!({
                "width": int("Pixels, 16 to 8192"),
                "height": int("Pixels, 16 to 8192"),
                "from_first_clip": flag("true goes back to taking the size from the first clip"),
            }),
            &[],
        ),
        tool(
            "set_frame_rate",
            "Sets how many frames a second the film has. Everything stays at the time it was, to the nearest frame, but frame numbers change: look at get_project again before using any. A project not told otherwise runs at its first clip's rate.",
            json!({
                "fps": number("Such as 24, 25, 29.97, 30 or 60; from 1 to 240"),
                "from_first_clip": flag("true goes back to the first clip's rate"),
            }),
            &[],
        ),
        tool(
            "set_light",
            "Turns the project's light: the way shadows aimed at the light fall, in degrees clockwise from right (45 is down and right).",
            json!({ "angle": number("Degrees, -180 to 180") }),
            &["angle"],
        ),
        tool("undo", "Takes back the last change, as Ctrl+Z in cannotcut.", json!({}), &[]),
        tool("redo", "Makes the last change taken back again.", json!({}), &[]),
        tool(
            "save",
            "Saves the project to its file, or to a new one.",
            json!({ "path": text("A .otio file to save to; the project's own file when left out") }),
            &[],
        ),
        tool(
            "save_next_version",
            "Saves the project as the next version beside its file (film_v3.otio becomes film_v4.otio, film.otio film_v2.otio) and goes on in the new file, so the old one stays as it is. Nothing is written over.",
            json!({}),
            &[],
        ),
        tool(
            "open_project",
            "Opens a project file (.otio) in place of the open one, which must have no unsaved work.",
            json!({ "path": text("The .otio file's full path") }),
            &["path"],
        ),
        tool(
            "new_project",
            "Starts a new, empty project in place of the open one, which must have no unsaved work.",
            json!({
                "path": text("A .otio file to save it to straight away"),
                "name": text("Its name"),
            }),
            &[],
        ),
        tool(
            "export",
            "Starts making the project into an MP4 film; check on it with export_status.",
            json!({
                "path": text("The .mp4 file to make"),
                "resolution": text("\"original\", or the shorter side in pixels such as \"1080\" or \"720\""),
                "quality": one_of(&["lower", "recommended", "higher"], "The bit rate"),
            }),
            &["path"],
        ),
        tool("export_status", "Says how the last export is getting on, or how it ended.", json!({}), &[]),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_named_once_and_lists_what_it_needs() {
        let tools = tools().as_array().unwrap();
        let mut names: Vec<&str> = tools.iter().map(|tool| tool["name"].as_str().unwrap()).collect();
        names.sort_unstable();
        let count = names.len();
        names.dedup();
        assert_eq!(names.len(), count);
        for tool in tools {
            let properties = tool["inputSchema"]["properties"].as_object().unwrap();
            for needed in tool["inputSchema"]["required"].as_array().unwrap() {
                assert!(properties.contains_key(needed.as_str().unwrap()), "{tool}");
            }
        }
        assert!(check("set_grade", &json!({ "clip": 1, "curves": {} })).is_ok());
        assert!(check("set_grade", &json!({ "clip": 1, "curve": {} })).is_err());
        assert!(check("set_grade", &json!({})).is_err());
        assert!(check("no_such_tool", &json!({})).is_err());
    }
}
