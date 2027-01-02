//! Makes a short film of one transition preset between two clips, to look at how it comes out
//! in an export: the first clip, then the second coming in over it by the preset. With
//! `--project`, the project is saved too, to open in the editor and compare with its viewer.
//!
//! Usage: `cargo run -p cannotcut-export --example transition_film -- <first clip> <second
//! clip> <film.mp4> "<preset name>" [frames per second] [--project=<file.otio>]`
//!
//! Each clip is taken as 6 seconds long; the transition lasts a second.

use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use cannotcut_export::{Event, Export, Options};
use cannotcut_timeline::{
    Edge, Edit, Media, NewClip, Placement, Rate, Timeline, Transition, presets,
};

const CLIP_SECONDS: i64 = 6;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = Vec::new();
    let mut project = None;
    for argument in std::env::args().skip(1) {
        match argument.strip_prefix("--project=") {
            Some(path) => project = Some(PathBuf::from(path)),
            None => arguments.push(argument),
        }
    }
    let usage = "usage: transition_film <first> <second> <film.mp4> <preset> [fps] [--project=<file>]";
    let [first, second, film, preset] = [0, 1, 2, 3].map(|index| arguments.get(index).cloned());
    let (Some(first), Some(second), Some(film), Some(preset)) = (first, second, film, preset)
    else {
        return Err(usage.into());
    };
    let fps: u32 = arguments.get(4).map_or(Ok(30), |fps| fps.parse())?;
    let recipe = presets()
        .iter()
        .find(|known| known.name.eq_ignore_ascii_case(&preset))
        .ok_or_else(|| format!("no preset called \"{preset}\""))?
        .recipe;

    let rate = Rate::new(fps, 1);
    let mut timeline = Timeline::new("transition", rate);
    let length = CLIP_SECONDS * i64::from(fps);
    let mut placed = Vec::new();
    for (index, path) in [first, second].iter().enumerate() {
        let path = std::fs::canonicalize(path)?;
        let media = Arc::new(Media::from_path(&path, rate, length));
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let clip = NewClip::whole(name, media, rate).ok_or("a clip with no frames")?;
        let at = index as i64 * length;
        let made = timeline.apply(&Edit::Place {
            track: 0,
            at,
            clip,
            mode: Placement::Insert,
        })?;
        placed.push(made.ok_or("a clip that was not placed")?);
    }
    let transition = Transition {
        recipe,
        duration: i64::from(fps),
        overlap: false,
    };
    timeline.apply(&Edit::SetTransition {
        clip: placed[1],
        edge: Edge::Start,
        transition: Some(transition),
    })?;
    if let Some(project) = &project {
        std::fs::write(project, timeline.to_otio())?;
        println!("saved {}", project.display());
    }

    let (sender, events) = mpsc::channel();
    let _export = Export::start(timeline, None, PathBuf::from(film), Options::default(), move |event| {
        let _ = sender.send(event);
    });
    for event in events {
        match event {
            Event::Started { width, height, encoder } => println!("{width}x{height} with {encoder}"),
            Event::Finished(Ok(_)) => {
                println!("done");
                break;
            }
            Event::Finished(Err(error)) => return Err(error.into()),
            _ => {}
        }
    }
    Ok(())
}
