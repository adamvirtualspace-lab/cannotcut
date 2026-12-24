//! However an export ends, whole, cancelled or by a clip that is not there, it says so and leaves
//! no half-made film: pictures are drawn on one thread and encoded on another, and neither may be
//! left waiting for the other.

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use cannotcut_export::{Event, Export, Options, Resolution, Summary};
use cannotcut_media::{FilmFormat, FilmWriter, picture_size};
use cannotcut_timeline::{Edit, Media, NewClip, Placement, Rate, Timeline};

const FRAMES: i64 = 90;
const TIMEOUT: Duration = Duration::from_secs(60);

/// A folder of the test's own, taken away when it ends.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("cannotcut-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder for the test");
        Self(folder)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_clip(path: &Path) {
    let film = FilmFormat {
        frames: 10_000,
        width: 320,
        height: 240,
        rate: (30, 1),
        sample_rate: 48_000,
        bit_rate: 500_000,
    };
    let mut writer = FilmWriter::create(path, film).expect("the test clip starts");
    for index in 0..FRAMES {
        writer.write_picture(index).expect("a picture is written");
    }
    writer.finish().expect("the test clip is finished");
}

/// The clips one after another.
fn timeline(clips: &[&Path]) -> Timeline {
    let rate = Rate::new(30, 1);
    let mut timeline = Timeline::new("test", rate);
    for (index, path) in clips.iter().enumerate() {
        let media = Arc::new(Media::from_path(path, rate, FRAMES));
        let clip = NewClip::whole("clip", media, rate).expect("a clip with frames");
        let at = index as i64 * FRAMES;
        let place = Edit::Place { track: 0, at, clip, mode: Placement::Insert };
        timeline.apply(&place).expect("the clip is placed");
    }
    timeline
}

/// Exports to `film` and waits for the end, cancelling at the first news of it when asked to.
fn export(timeline: Timeline, film: &Path, cancel: bool) -> Result<Summary, String> {
    let (sender, events) = mpsc::channel();
    let options = Options { resolution: Resolution::Original, ..Options::default() };
    let export = Export::start(timeline, None, film.to_path_buf(), options, move |event| {
        let _ = sender.send(event);
    });
    loop {
        match events.recv_timeout(TIMEOUT).expect("the export goes on or ends") {
            Event::Finished(result) => return result,
            _ if cancel => export.cancel(),
            _ => {}
        }
    }
}

fn files(folder: &Folder) -> usize {
    std::fs::read_dir(&folder.0).expect("the folder is there").count()
}

#[test]
fn a_whole_film_has_every_frame() {
    let folder = Folder::new("whole");
    let (clip, film) = (folder.0.join("clip.mp4"), folder.0.join("film.mp4"));
    write_clip(&clip);
    let summary = export(timeline(&[&clip, &clip]), &film, false).expect("the film is made");
    assert_eq!(summary.frames, 2 * FRAMES);
    assert_eq!(picture_size(&film).expect("the film opens"), (320, 240));
    assert_eq!(files(&folder), 2);
}

#[test]
fn a_cancelled_export_stops_and_leaves_nothing() {
    let folder = Folder::new("cancelled");
    let (clip, film) = (folder.0.join("clip.mp4"), folder.0.join("film.mp4"));
    write_clip(&clip);
    let ended = export(timeline(&[clip.as_path(); 20]), &film, true);
    assert_eq!(ended.map(|summary| summary.frames), Err("cancelled".to_string()));
    assert_eq!(files(&folder), 1);
}

#[test]
fn a_missing_clip_ends_the_export_with_its_name() {
    let folder = Folder::new("missing");
    let (clip, film) = (folder.0.join("clip.mp4"), folder.0.join("film.mp4"));
    write_clip(&clip);
    let gone = folder.0.join("gone.mp4");
    let error = export(timeline(&[&clip, &gone]), &film, false).expect_err("a clip is missing");
    assert!(error.contains("clip"), "{error}");
    assert_eq!(files(&folder), 1);
}
