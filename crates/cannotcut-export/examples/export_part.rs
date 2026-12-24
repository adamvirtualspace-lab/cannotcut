//! Exports some seconds of a project and says where the time went.
//!
//! Usage: `export_part <project.otio> <film.mp4> <from> <seconds> [resolution] [quality]`.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Instant;

use cannotcut_export::{Event, Export, Options, Quality, Resolution};
use cannotcut_timeline::Timeline;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Before any other thread is there to read it.
    unsafe { std::env::set_var("CANNOTCUT_EXPORT_TIMES", "1") };
    let usage = "usage: export_part <project.otio> <film.mp4> <from> <seconds> [resolution] [quality]";
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [project, film, from, seconds, rest @ ..] = arguments.as_slice() else {
        return Err(usage.into());
    };
    let began = Instant::now();
    let project = PathBuf::from(project);
    let timeline = Timeline::load(&project)?;
    println!("loaded in {:.2} s", began.elapsed().as_secs_f64());
    let rate = timeline.rate().as_f64();
    let frame = |seconds: &String| seconds.parse::<f64>().map(|seconds| (seconds * rate).round() as i64);
    let from = frame(from)?;
    let mut options = Options { part: Some((from, from + frame(seconds)?)), ..Options::default() };
    if let Some(resolution) = rest.first() {
        options.resolution = Resolution::from_key(resolution).ok_or(usage)?;
    }
    if let Some(quality) = rest.get(1) {
        options.quality = Quality::from_key(quality).ok_or(usage)?;
    }
    let (sender, events) = mpsc::channel();
    let folder = project.parent().map(PathBuf::from);
    let _export = Export::start(timeline, folder, PathBuf::from(film), options, move |event| {
        let _ = sender.send(event);
    });
    for event in events {
        match event {
            Event::Started { width, height, encoder } => println!("{width}x{height} with {encoder}"),
            Event::Progress { .. } => {}
            Event::Finished(Ok(summary)) => {
                let took = summary.took.as_secs_f64();
                println!("{:.1} frames a second, {:.2} times as fast as it plays", summary.frames as f64 / took, summary.frames as f64 / rate / took);
                return Ok(());
            }
            Event::Finished(Err(error)) => return Err(error.into()),
        }
    }
    Err("the export stopped without saying why".into())
}
