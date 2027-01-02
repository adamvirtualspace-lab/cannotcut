//! Photos: the one picture is there whenever it is asked for, and the right way up.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use cannotcut_media::{ClipReader, Event, FilmPicture, Options, Output, Pixels, Scrubber, picture_size, png, probe};

const RED: [u8; 3] = [220, 30, 30];
const BLUE: [u8; 3] = [30, 30, 220];

fn file(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("cannotcut-photo-{}-{name}", std::process::id()))
}

/// Takes a file away once the scrubber's thread has let go of it.
fn remove(path: &Path) {
    for _ in 0..50 {
        if std::fs::remove_file(path).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(40));
    }
    panic!("{} is still held", path.display());
}

/// A PNG 320 by 200, red on the left and blue on the right.
fn write_png(name: &str) -> PathBuf {
    let path = file(name);
    let rgb: Vec<u8> = (0..320 * 200).flat_map(|at| if at % 320 < 160 { RED } else { BLUE }).collect();
    std::fs::write(&path, png(&rgb, 320, 200).unwrap()).unwrap();
    path
}

#[test]
fn a_photo_as_large_as_a_cameras_shows() {
    // Full of detail, so that its file is large.
    let (width, height) = (1600, 1200);
    let mut seed = 1u32;
    let rgb: Vec<u8> = (0..width * height * 3)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            120 + (seed >> 26) as u8
        })
        .collect();
    let from = file("large.png");
    std::fs::write(&from, png(&rgb, width, height).unwrap()).unwrap();
    let mut picture = FilmPicture::blank(width, height);
    ClipReader::open(&from, false).unwrap().draw(0, &mut picture).unwrap();
    let path = file("large.jpg");
    std::fs::write(&path, picture.to_jpeg().unwrap()).unwrap();
    thread::scope(|scope| {
        for path in [&from, &path] {
            scope.spawn(move || {
                assert!(scrubbed(path).iter().all(|(.., pixels)| pixels[0] > 90));
                let mut picture = FilmPicture::blank(160, 120);
                ClipReader::open(path, true).unwrap().draw(0, &mut picture).unwrap();
                assert!(picture.to_rgb()[0] > 90);
                remove(path);
            });
        }
    });
}

/// The same as a JPEG with a note of how to turn it.
fn write_jpeg(name: &str, turn: u8) -> PathBuf {
    let from = write_png(&format!("{name}.png"));
    let mut picture = FilmPicture::blank(320, 200);
    ClipReader::open(&from, false).unwrap().draw(0, &mut picture).unwrap();
    std::fs::remove_file(from).unwrap();
    assert!(is_near(&picture.to_rgb()[30..33], RED), "the PNG is read");
    let jpeg = picture.to_jpeg().unwrap();
    let mut noted = jpeg[..2].to_vec();
    noted.extend([0xFF, 0xE1, 0, 34]);
    noted.extend(b"Exif\0\0MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0");
    noted.extend([turn, 0, 0, 0, 0, 0, 0]);
    noted.extend(&jpeg[2..]);
    let path = file(name);
    std::fs::write(&path, noted).unwrap();
    path
}

/// Near enough: a film's picture put in a JPEG comes back with its reds a little darker.
fn is_near(pixel: &[u8], color: [u8; 3]) -> bool {
    pixel.iter().zip(color).all(|(is, wanted)| is.abs_diff(wanted) < 32)
}

/// Every exact picture from a scrubber asked again and again, resting in between.
fn scrubbed(path: &Path) -> Vec<(u32, u32, Vec<u8>)> {
    let options = Options { output: Output::Rgba, cache_bytes: 0, resting_cache_bytes: 0, ..Options::default() };
    let (sender, events) = mpsc::channel();
    let mut scrubber = Scrubber::open(path, options, move |event| drop(sender.send(event))).unwrap();
    let mut made = Vec::new();
    for (round, size) in [(1280, 720), (1280, 720), (100, 100)].into_iter().enumerate() {
        if round == 1 {
            scrubber.rest();
            thread::sleep(Duration::from_millis(6500));
        }
        // The viewer changed size: what is cached is of no use.
        scrubber.set_max_preview(size);
        let request = scrubber.request(0);
        made.push(loop {
            match events.recv_timeout(Duration::from_secs(20)).expect("a picture arrives") {
                Event::Picture(picture) if picture.request == request && picture.exact => {
                    let Pixels::Rgba(pixels) = picture.pixels else { panic!("not in RGBA") };
                    break (picture.width, picture.height, pixels);
                }
                Event::Failed(error) => panic!("{error}"),
                _ => {}
            }
        });
    }
    made
}

#[test]
fn a_photo_shows_again_after_a_rest_and_at_another_size() {
    let path = write_png("plain.png");
    let made = scrubbed(&path);
    assert_eq!(made.iter().map(|made| (made.0, made.1)).collect::<Vec<_>>(), [(320, 200), (320, 200), (100, 62)]);
    for (width, _, pixels) in made {
        assert!(is_near(&pixels[..3], RED) && is_near(&pixels[width as usize * 4 - 4..][..3], BLUE));
    }
    remove(&path);
}

#[test]
fn a_photo_kept_sideways_is_shown_upright() {
    // Turned clockwise, what was on the left comes to the top; the other way, to the bottom.
    for (turn, top, bottom) in [(6, RED, BLUE), (8, BLUE, RED)] {
        let path = write_jpeg(&format!("turn{turn}.jpg"), turn);
        assert_eq!(picture_size(&path).unwrap(), (200, 320));
        let facts = probe(&path).unwrap();
        assert_eq!((facts.width, facts.height), (200, 320));
        let mut reader = ClipReader::open(&path, true).unwrap();
        assert_eq!(reader.size(), (200, 320));
        let mut picture = FilmPicture::blank(200, 320);
        // A film asks for it at every frame.
        for _ in 0..3 {
            reader.draw(0, &mut picture).unwrap();
        }
        let rgb = picture.to_rgb();
        assert!(is_near(&rgb[30..33], top), "{:?}", &rgb[30..33]);
        assert!(is_near(&rgb[rgb.len() - 33..][..3], bottom), "{:?}", &rgb[rgb.len() - 33..][..3]);
        drop(reader);
        let (width, height, pixels) = scrubbed(&path).remove(1);
        assert_eq!((width, height), (200, 320));
        assert!(is_near(&pixels[40..43], top) && is_near(&pixels[pixels.len() - 44..][..3], bottom));
        remove(&path);
    }
    let path = write_jpeg("turn3.jpg", 3);
    let mut picture = FilmPicture::blank(320, 200);
    ClipReader::open(&path, true).unwrap().draw(0, &mut picture).unwrap();
    assert!(is_near(&picture.to_rgb()[30..33], BLUE));
    remove(&path);
}
