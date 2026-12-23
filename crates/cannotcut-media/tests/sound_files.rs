//! Files with sound alone, which are told apart from videos when they are added.

use std::path::PathBuf;

use cannotcut_media::{AudioReader, picture_size, probe};

fn data(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)
}

#[test]
fn a_cover_does_not_make_a_sound_file_a_video() {
    let facts = probe(&data("cover.mp3")).unwrap();
    assert!(facts.has_sound && !facts.has_pictures);
    assert!((facts.seconds - 1.0).abs() < 0.1, "{} s", facts.seconds);
    assert!(picture_size(&data("cover.mp3")).is_err());
    assert!(AudioReader::open(&data("cover.mp3"), 48_000).unwrap().is_some());
}

#[test]
fn a_wav_has_sound_alone() {
    let facts = probe(&data("ramp.wav")).unwrap();
    assert!(facts.has_sound && !facts.has_pictures && facts.seconds > 0.0);
}

#[test]
fn sound_is_heard_from_the_start_where_seeking_before_it_fails() {
    let waveform = cannotcut_media::Waveform::read(&data("tone.tta"), 100).unwrap().unwrap();
    assert!(waveform.peak(0.1, 0.9) > 0.05, "the first second is silent");
}
