//! Draws frames of a project as the film would have them, as JPEG files: to compare what two
//! versions of the drawing make.
//!
//! Usage: `stills <project.otio> <folder> <seconds>...`

use std::path::{Path, PathBuf};

use cannotcut_export::still;
use cannotcut_timeline::Timeline;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [project, folder, times @ ..] = arguments.as_slice() else {
        return Err("usage: stills <project.otio> <folder> <seconds>...".into());
    };
    let timeline = Timeline::load(Path::new(project))?;
    std::fs::create_dir_all(folder)?;
    let name = Path::new(project).file_stem().unwrap_or_default().to_string_lossy();
    for time in times {
        let frame = (time.parse::<f64>()? * timeline.rate().as_f64()).round() as i64;
        let drawn = still(&timeline, Path::new(project).parent(), frame, 3840)?;
        std::fs::write(PathBuf::from(folder).join(format!("{name}_{time}.jpg")), drawn.jpeg)?;
    }
    Ok(())
}
