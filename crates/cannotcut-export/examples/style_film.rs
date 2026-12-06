//! Makes a short film of shadows and lines, to look at how they come out in an export: a clip
//! with a smaller copy of it over it, the copy with a drop shadow, an outline and an inner
//! line, and words over both with a shadow, an outline and an inner shadow. With `--project`,
//! the project is saved too, to open in the editor and compare with its viewer.
//!
//! Usage: `cargo run -p cannotcut-export --example style_film -- <clip> <film.mp4>
//! [--project=<file.otio>]`

use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use cannotcut_export::{Event, Export, Options};
use cannotcut_timeline::{
    Aim, Edit, Line, Media, NewClip, Placement, Rate, Shadow, Style, Timeline, Title, TrackKind,
    Transform,
};

const SECONDS: i64 = 3;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = Vec::new();
    let mut project = None;
    for argument in std::env::args().skip(1) {
        match argument.strip_prefix("--project=") {
            Some(path) => project = Some(PathBuf::from(path)),
            None => arguments.push(argument),
        }
    }
    let usage = "usage: style_film <clip> <film.mp4> [--project=<file>]";
    let (Some(clip), Some(film)) = (arguments.first(), arguments.get(1)) else {
        return Err(usage.into());
    };
    let rate = Rate::new(30, 1);
    let length = SECONDS * 30;
    let mut timeline = Timeline::new("styles", rate);
    let path = std::fs::canonicalize(clip)?;
    let media = Arc::new(Media::from_path(&path, rate, length));
    for (index, name) in ["Over", "Words"].into_iter().enumerate() {
        timeline.apply(&Edit::AddTrack {
            index: index + 1,
            kind: TrackKind::Video,
            name: name.to_string(),
        })?;
    }
    let mut placed = Vec::new();
    for track in 0..2 {
        let clip = NewClip::whole("clip", media.clone(), rate).ok_or("a clip with no frames")?;
        let made = timeline.apply(&Edit::Place {
            track,
            at: 0,
            clip,
            mode: Placement::Overwrite,
        })?;
        placed.push(made.ok_or("a clip that was not placed")?);
    }
    let words = NewClip::title(Title::new("Shadows"), length, rate);
    let made = timeline.apply(&Edit::Place {
        track: 2,
        at: 0,
        clip: words,
        mode: Placement::Overwrite,
    })?;
    placed.push(made.ok_or("words that were not placed")?);

    let over = placed[1];
    timeline.apply(&Edit::SetTransform {
        clip: over,
        transform: Transform {
            x: 0.15,
            y: 0.1,
            scale_x: 0.45,
            scale_y: 0.45,
            rotation: -8.0,
            ..Transform::IDENTITY
        },
    })?;
    let over_style = Style {
        shadow: Shadow {
            on: true,
            distance: 0.03,
            blur: 0.04,
            opacity: 0.8,
            ..Shadow::NONE
        },
        outline: Line {
            on: true,
            color: [255, 255, 255],
            width: 0.008,
            ..Line::NONE
        },
        inner_line: Line {
            on: true,
            color: [255, 200, 0],
            width: 0.006,
            ..Line::NONE
        },
        ..Style::NONE
    };
    timeline.apply(&Edit::SetStyle {
        clip: over,
        style: over_style,
        keyframes: Default::default(),
    })?;
    let word_style = Style {
        shadow: Shadow {
            on: true,
            distance: 0.02,
            blur: 0.01,
            aim: Aim::Clip(over),
            ..Shadow::NONE
        },
        outline: Line {
            on: true,
            color: [200, 0, 80],
            width: 0.006,
            ..Line::NONE
        },
        inner_shadow: Shadow {
            on: true,
            distance: 0.008,
            blur: 0.006,
            opacity: 0.7,
            ..Style::NONE.inner_shadow
        },
        ..Style::NONE
    };
    timeline.apply(&Edit::SetStyle {
        clip: placed[2],
        style: word_style,
        keyframes: Default::default(),
    })?;
    timeline.apply(&Edit::SetLight { angle: 60.0 })?;
    // With STYLE_FILM_GRADE set, the clip underneath is graded too, to compare the viewer's
    // grading with the film's.
    if std::env::var_os("STYLE_FILM_GRADE").is_some() {
        use cannotcut_timeline::{Grade, ToneCurve, Wheel};
        let mut grade = Grade {
            exposure: 0.4,
            ..Grade::NEUTRAL
        };
        grade.bands[5] = [1.0, 0.0, 0.0];
        grade.curves[0] = ToneCurve::through(&[[0.25, 0.15], [0.75, 0.85]]).ok_or("a curve")?;
        grade.wheels[2] = Wheel { x: -0.5, y: -0.6, level: 0.0 };
        timeline.apply(&Edit::SetGrade { clip: placed[0], grade })?;
    }
    // To time the film without them.
    if std::env::var_os("STYLE_FILM_PLAIN").is_some() {
        for clip in [over, placed[2]] {
            timeline.apply(&Edit::SetStyle {
                clip,
                style: Style::NONE,
                keyframes: Default::default(),
            })?;
        }
    }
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
