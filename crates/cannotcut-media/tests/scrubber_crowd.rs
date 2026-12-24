//! Scrubbing fast across many clips opens a scrubber for each and drops it again at once. Those
//! must not all be opened: their decoders would pile up and use up the computer's memory.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use cannotcut_media::{Event, FilmFormat, FilmWriter, Options, Output, Scrubber};

const PASSED: usize = 60;
const TIMEOUT: Duration = Duration::from_secs(30);

fn write_clip() -> PathBuf {
    let path = std::env::temp_dir().join(format!("cannotcut-crowd-{}.mp4", std::process::id()));
    let film = FilmFormat {
        frames: 10_000,
        width: 320,
        height: 240,
        rate: (30, 1),
        sample_rate: 48_000,
        bit_rate: 500_000,
    };
    let mut writer = FilmWriter::create(&path, film).expect("the test clip starts");
    for index in 0..30 {
        writer.write_picture(index).expect("a picture is written");
    }
    writer.finish().expect("the test clip is finished");
    path
}

#[test]
fn clips_scrubbed_past_are_not_opened() {
    let path = write_clip();
    let options = Options {
        output: Output::Yuv,
        ..Options::default()
    };
    // Every scrubber holds a sender until its thread ends.
    let (opened, passed_opened) = mpsc::channel();
    for _ in 0..PASSED {
        let opened = opened.clone();
        let mut passed = Scrubber::open(&path, options, move |event| {
            if matches!(event, Event::Opened(_)) {
                let _ = opened.send(());
            }
        })
        .expect("the scrubber starts");
        passed.request(5);
    }
    drop(opened);

    // The clip the pointer stops on still comes up.
    let (sender, events) = mpsc::channel();
    let mut stopped_on = Scrubber::open(&path, options, move |event| {
        let _ = sender.send(event);
    })
    .expect("the scrubber starts");
    let request = stopped_on.request(20);
    loop {
        match events.recv_timeout(TIMEOUT).expect("a picture arrives") {
            Event::Picture(picture) if picture.request == request && picture.exact => {
                assert_eq!(picture.frame, 20);
                break;
            }
            Event::Failed(error) => panic!("decoding failed: {error}"),
            _ => {}
        }
    }
    // Ends once the threads of all the clips passed have.
    let opened = passed_opened.iter().count();
    assert!(opened < PASSED / 2, "{opened} of {PASSED} clips passed were opened");

    drop(stopped_on);
    let _ = std::fs::remove_file(&path);
}
