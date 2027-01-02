//! Export for cannotcut: a timeline made into an MP4 film, picture by picture with its sound,
//! on a thread of its own, at the size and quality asked for.

mod awake;
mod choices;
mod emoji;
mod fonts;
mod shape;
mod steadying;
mod title;

pub use choices::{Options, Quality, Resolution};
pub use fonts::{font_file, installed_font, installed_fonts, warm_fonts};
pub use shape::{Shape, content_box, signed_distances};
pub use steadying::{can_steady, measured_shake, shown_frames};
pub use title::{Block, TitlePicture, draw_posed_title, draw_title, title_content, title_distances, to_yuv};

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use cannotcut_audio::{Mixer, frame_to_sample};
use cannotcut_media::timing::{self, Work, timed};
use cannotcut_media::{CHANNELS, give_way, ClipReader, FilmFormat, FilmPicture, FilmWriter, Held, fit, picture_size};
use cannotcut_timeline::{BENT, HideWay, Affine, ClipId, Drawn, Framing, Grade, Shot, Timeline, Title, shadow_offset};

const SAMPLE_RATE: u32 = 48_000;
/// Sound is mixed this many samples at a time.
const CHUNK: usize = 1024;
/// Pictures drawn while others are encoded.
const PICTURES_AHEAD: usize = 2;
/// Frames whose clips are read, and whose colours are changed, while others are laid together.
const FRAMES_AHEAD: usize = 2;
/// Pictures kept to read clips into again.
const MOST_SPARES: usize = 12;
/// How often progress is reported.
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// Clips whose readers are kept open, for timelines that go back and forth between them; and
/// as many more as there are layers at a frame.
const OPEN_READERS: usize = 3;
/// Titles kept drawn, for timelines that go back and forth between them.
const DRAWN_TITLES: usize = 8;
/// How many grades' tables are kept, 16 MB each.
const GRADE_TABLES: usize = 4;

/// What the grades met last make of each luma sample ([`FilmPicture::luma_table`]), the one
/// met last at the front.
#[derive(Default)]
struct GradeTables(Vec<(Grade, Option<Vec<u8>>)>);

impl GradeTables {
    /// The table of `grade`, made when it is met a second time: one that changes with every
    /// frame, by its keyframes, is quicker worked out as it is than looked up.
    fn of(&mut self, grade: Grade) -> Option<&[u8]> {
        match self.0.iter().position(|(met, _)| *met == grade) {
            Some(at) => {
                self.0[..=at].rotate_right(1);
                let table = &mut self.0[0].1;
                Some(table.get_or_insert_with(|| FilmPicture::luma_table(&grade.coloring())))
            }
            None => {
                self.0.truncate(GRADE_TABLES - 1);
                self.0.insert(0, (grade, None));
                None
            }
        }
    }
}

/// What an export reports while it runs.
#[derive(Clone, Debug)]
pub enum Event {
    /// The film file is open: its size, and the video encoder that makes it.
    Started {
        width: u32,
        height: u32,
        encoder: &'static str,
    },
    /// Frames made so far, of how many.
    Progress { done: i64, total: i64 },
    /// The film is written, or why not.
    Finished(Result<Summary, String>),
}

#[derive(Clone, Debug)]
pub struct Summary {
    pub path: PathBuf,
    pub frames: i64,
    pub took: Duration,
}

/// An export under way. Dropping it does not stop it; [`cancel`](Self::cancel) does.
pub struct Export {
    cancelled: Arc<AtomicBool>,
}

impl Export {
    /// Starts making `timeline` into a film at `path` and returns at once. `folder` is where
    /// the project file is, for clips whose paths are relative to it. `sink` is called on the
    /// export's thread.
    pub fn start(
        timeline: Timeline,
        folder: Option<PathBuf>,
        path: PathBuf,
        options: Options,
        mut sink: impl FnMut(Event) + Send + 'static,
    ) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let started = thread::Builder::new().name("cannotcut-export".to_string()).spawn({
            let cancelled = cancelled.clone();
            move || {
                let place = (folder.as_deref(), path.as_path());
                let result = run(&timeline, place, options, &cancelled, &mut sink);
                sink(Event::Finished(result));
            }
        });
        if let Err(error) = started {
            // The sink went with the thread that was not made; nothing can be reported.
            eprintln!("export: {error}");
        }
        Self { cancelled }
    }

    /// Stops the export; the part made so far is thrown away.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

fn run(
    timeline: &Timeline,
    (folder, path): (Option<&Path>, &Path),
    options: Options,
    cancelled: &AtomicBool,
    sink: &mut dyn FnMut(Event),
) -> Result<Summary, String> {
    let began = Instant::now();
    let _awake = awake::Awake::keep();
    let whole = timeline.duration();
    let (from, to) = options.part.unwrap_or((0, whole));
    let (from, to) = (from.max(0), to.min(whole));
    let total = to - from;
    if total <= 0 {
        return Err("there is nothing on the timeline to export".to_string());
    }
    let locate = |shot: &Shot| -> Result<PathBuf, String> {
        shot.file(folder)
            .ok_or_else(|| format!("the media of \"{}\" is missing", shot.clip.name))
    };

    // Without a canvas chosen the film takes its shape from the first clip on the main track,
    // as the project's pictures were first seen; inside a nested project if that is what it
    // plays.
    let source = match timeline.canvas() {
        Some(canvas) => canvas,
        None => {
            let first = timeline
                .first_shot()
                .ok_or_else(|| "there are no clips with media on the timeline".to_string())?;
            let first_path = locate(&first)?;
            picture_size(&first_path).map_err(|error| format!("{}: {error}", first.clip.name))?
        }
    };
    let rate = timeline.rate();
    let (width, height) = options.resolution.film_size(source);
    let film = FilmFormat {
        frames: total,
        width,
        height,
        rate: (rate.num, rate.den),
        sample_rate: SAMPLE_RATE,
        bit_rate: options.quality.bit_rate((width, height), rate),
    };

    // Written under another name, and only given its own once it is whole.
    let mut partial = path.as_os_str().to_owned();
    partial.push(".exporting");
    let partial = PathBuf::from(partial);
    let made = make(timeline, folder, &partial, film, (from, to), cancelled, sink, &locate);
    match made {
        Ok(()) => {
            fs::rename(&partial, path).map_err(|error| format!("finish the film: {error}"))?;
            Ok(Summary {
                path: path.to_path_buf(),
                frames: total,
                took: began.elapsed(),
            })
        }
        Err(error) => {
            let _ = fs::remove_file(&partial);
            Err(error)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn make(
    timeline: &Timeline,
    folder: Option<&Path>,
    path: &Path,
    film: FilmFormat,
    (from, to): (i64, i64),
    cancelled: &AtomicBool,
    sink: &mut dyn FnMut(Event),
    locate: &(dyn Fn(&Shot) -> Result<PathBuf, String> + Sync),
) -> Result<(), String> {
    let mut writer = FilmWriter::create(path, film).map_err(|error| error.to_string())?;
    sink(Event::Started {
        width: film.width,
        height: film.height,
        encoder: writer.encoder,
    });
    let total = to - from;
    let rate = timeline.rate();
    let began = Instant::now();
    let mut mixer = Mixer::new(timeline.clone(), from, SAMPLE_RATE, folder.map(Path::to_path_buf));
    let mut sound = vec![0.0; CHUNK * CHANNELS];
    let mut reported = Instant::now();
    // A film is made in stages, each on a thread of its own and a frame or two behind the one
    // before: clips are read, their colours changed, the frame laid together, and here encoded.
    // Pictures go round: drawn, encoded, and back to be drawn into again.
    thread::scope(|scope| -> Result<(), String> {
        let (drawn_to, drawn) = mpsc::channel();
        let (empty_to, empty) = mpsc::channel();
        for _ in 0..PICTURES_AHEAD {
            let _ = empty_to.send(writer.spare_picture());
        }
        let like = writer.spare_picture();
        let (gathered_to, gathered) = mpsc::sync_channel::<Result<ReadyShots, String>>(FRAMES_AHEAD);
        let (graded_to, graded) = mpsc::sync_channel::<Result<ReadyShots, String>>(FRAMES_AHEAD);
        let (used_to, used) = mpsc::channel::<FilmPicture>();
        let start = |name: &str| {
            thread::Builder::new().name(format!("cannotcut-{name}"))
        };
        let not_started = |error| format!("start drawing: {error}");
        let gather_like = like.blank_like();
        // Each stage ends when the one after does, or the export, early or not: their channels
        // close.
        start("gather")
            .spawn_scoped(scope, move || {
                give_way();
                let mut gatherer = Gatherer::new(timeline, locate, &gather_like, true);
                for index in from..to {
                    used.try_iter().for_each(|picture| gatherer.give_back(picture));
                    let ready = timed(Work::Gathered, || gatherer.gather(index));
                    let failed = ready.is_err();
                    if gathered_to.send(ready).is_err() || failed {
                        break;
                    }
                }
            })
            .map_err(not_started)?;
        start("grade")
            .spawn_scoped(scope, move || {
                give_way();
                let mut tables = GradeTables::default();
                for (index, mut ready) in (from..to).zip(gathered) {
                    if let Ok(ready) = &mut ready {
                        grade_shots(&mut tables, &timeline.shots_at(index), ready);
                    }
                    if graded_to.send(ready).is_err() {
                        break;
                    }
                }
            })
            .map_err(not_started)?;
        start("draw")
            .spawn_scoped(scope, move || {
                give_way();
                let mut composer = Composer::new(timeline, &like);
                for ((index, ready), mut picture) in (from..to).zip(graded).zip(empty) {
                    let result = ready.map(|mut ready| {
                        timed(Work::Drawn, || composer.draw(index, &mut picture, &mut ready));
                        for ready in ready.into_iter().flatten() {
                            let _ = used_to.send(ready.picture);
                        }
                        picture
                    });
                    let failed = result.is_err();
                    if drawn_to.send(result).is_err() || failed {
                        break;
                    }
                }
            })
            .map_err(not_started)?;
        for index in 0..total {
            if cancelled.load(Ordering::Relaxed) {
                return Err("cancelled".to_string());
            }
            let mut picture: FilmPicture =
                timed(Work::Wait, || drawn.recv()).map_err(|_| "drawing the pictures stopped".to_string())??;
            writer.swap_picture(&mut picture).map_err(|error| error.to_string())?;
            let _ = empty_to.send(picture);
            timed(Work::Encode, || writer.write_picture(index)).map_err(|error| error.to_string())?;

            // The sound up to the end of this frame.
            let until = frame_to_sample(from + index + 1, rate, SAMPLE_RATE);
            while mixer.position() < until && !mixer.finished() {
                let wanted = ((until - mixer.position()) as usize).min(CHUNK);
                timed(Work::Sound, || {
                    let count = mixer.mix(&mut sound[..wanted * CHANNELS]);
                    writer.write_sound(&sound[..count * CHANNELS])
                })
                .map_err(|error| error.to_string())?;
                if let Some(problem) = mixer.problem.take() {
                    return Err(problem);
                }
            }

            if reported.elapsed() >= PROGRESS_EVERY {
                reported = Instant::now();
                sink(Event::Progress {
                    done: index + 1,
                    total,
                });
            }
        }
        Ok(())
    })?;
    sink(Event::Progress { done: total, total });
    timed(Work::Encode, || writer.finish()).map_err(|error| error.to_string())?;
    if timing::kept() {
        eprint!("{total} frames in {:.1} s\n{}", began.elapsed().as_secs_f64(), timing::report(total));
    }
    Ok(())
}

/// The size to read a clip's pictures at when `framing` shows them larger than they fit inside a
/// film of `film` pixels: about as large as they are seen, and no larger than the `source` is.
/// None when fitted is large enough. It goes in steps, so a clip growing by keyframes is not read
/// at another size for every frame.
fn larger_than_fitted(framing: &Framing, film: (u32, u32), source: (u32, u32)) -> Option<(u32, u32)> {
    let fitted = fit(source.0, source.1, film.0, film.1);
    let Affine([across_x, across_y, up_x, up_y, ..]) = framing.corners(film, fitted);
    let (width, height) = (film.0 as f32, film.1 as f32);
    let across = (across_x * width).hypot(across_y * height) / fitted.0 as f32;
    let up = (up_x * width).hypot(up_y * height) / fitted.1 as f32;
    // Held steady it is enlarged inside its own edges too.
    let steady = framing.2.steadied().map_or(1.0, |read| {
        let [a, b, c, d, ..] = read.turned;
        1.0 / (a * d - b * c).abs().sqrt().max(0.1)
    });
    let seen = (across.max(up) * steady * 4.0 - 0.01).ceil() / 4.0;
    if seen <= 1.0 || source.0 <= fitted.0 {
        return None;
    }
    let scaled = |side: u32| ((side as f32 * seen).min(16_384.0) as u32) & !1;
    let size = (scaled(fitted.0), scaled(fitted.1));
    Some(if size.0 >= source.0 { (source.0 & !1, source.1 & !1) } else { size })
}

/// A frame of a timeline drawn on its own, as the film would show it.
pub struct Still {
    pub width: u32,
    pub height: u32,
    /// The picture as a JPEG file.
    pub jpeg: Vec<u8>,
}

/// Draws frame `frame` of `timeline` as the film would show it, no wider or taller than
/// `longest` pixels. `folder` is where the project file is, for clips whose paths are
/// relative to it. The frame takes its shape from the film's source as an export does; a
/// timeline with only words is drawn 16 by 9.
pub fn still(timeline: &Timeline, folder: Option<&Path>, frame: i64, longest: u32) -> Result<Still, String> {
    let mut drawn = None;
    draw_stills(timeline, folder, &[frame], longest, |_, picture| drawn = Some(still_of(picture)))?;
    drawn.ok_or("no frame was drawn")?
}

fn still_of(picture: &FilmPicture) -> Result<Still, String> {
    let (width, height) = picture.size();
    let jpeg = picture.to_jpeg().map_err(|error| error.to_string())?;
    Ok(Still { width, height, jpeg })
}

/// A frame drawn at the film's full size: its width and height, and its red, green and blue row
/// by row.
pub fn frame_rgb(timeline: &Timeline, folder: Option<&Path>, frame: i64) -> Result<(u32, u32, Vec<u8>), String> {
    let mut drawn = None;
    draw_stills(timeline, folder, &[frame], u32::MAX, |_, picture| {
        let (width, height) = picture.size();
        drawn = Some((width, height, picture.to_rgb()));
    })?;
    drawn.ok_or_else(|| "no frame was drawn".to_string())
}

/// The same as a PNG file.
pub fn frame_png(timeline: &Timeline, folder: Option<&Path>, frame: i64) -> Result<Vec<u8>, String> {
    let (width, height, rgb) = frame_rgb(timeline, folder, frame)?;
    cannotcut_media::png(&rgb, width, height).map_err(|error| error.to_string())
}

/// Draws several frames side by side, row after row, as one picture no wider or taller than
/// `longest`, each with its time in seconds and its number under it.
pub fn sheet(timeline: &Timeline, folder: Option<&Path>, frames: &[i64], longest: u32) -> Result<Still, String> {
    const GAP: u32 = 4;
    const STRIP: u32 = 24;
    let count = frames.len().max(1) as u32;
    let columns = (f64::from(count).sqrt().ceil() as u32).max(1);
    let rows = count.div_ceil(columns);
    let mut made: Option<FilmPicture> = None;
    let mut size = (0, 0);
    let side = (longest / columns).saturating_sub(GAP).max(32);
    // Room for the words under each, whatever the shape of the frames.
    let side = side.min((longest / rows).saturating_sub(GAP + STRIP).max(32));
    draw_stills(timeline, folder, frames, side, |index, picture| {
        let (wide, high) = picture.size();
        let sheet = made.get_or_insert_with(|| {
            size = (columns * (wide + GAP), rows * (high + STRIP + GAP));
            picture.blank_sized(size.0, size.1)
        });
        let (across, down) = sheet.size();
        // Where `area` pixels at (left, top) go on the sheet, as `lay_over` has it.
        let place = |left: u32, top: u32, width: u32, height: u32| {
            let share = |part: u32, all: u32| part as f32 / all as f32;
            [
                share(width, across), 0.0, 0.0, share(height, down),
                share(2 * left + width, across) - 1.0, 1.0 - share(2 * top + height, down),
            ]
        };
        let (left, top) = ((index as u32 % columns) * (wide + GAP), (index as u32 / columns) * (high + STRIP + GAP));
        sheet.lay_over(picture, [0, 0, wide, high], place(left, top, wide, high), 1.0, None, None);
        let frame = frames[index];
        let words = format!("{:.2} s   ({frame})", frame as f64 / timeline.rate().as_f64());
        let title = cannotcut_timeline::Title { size: 0.4, ..cannotcut_timeline::Title::new(words) };
        let drawn = draw_title(&title, (wide, 2 * STRIP));
        let mut label = picture.blank_sized(wide, 2 * STRIP);
        label.fill(&drawn.luma, &drawn.chroma, drawn.alpha);
        sheet.lay_over(&label, [0, STRIP / 2, wide, STRIP], place(left, top + high, wide, STRIP), 1.0, None, None);
    })?;
    still_of(&made.ok_or("no frame was drawn")?)
}

/// Draws `frames` one after another, giving each with its place among them to `drawn`.
fn draw_stills(
    timeline: &Timeline,
    folder: Option<&Path>,
    frames: &[i64],
    longest: u32,
    mut drawn: impl FnMut(usize, &FilmPicture),
) -> Result<(), String> {
    let locate = |shot: &Shot| -> Result<PathBuf, String> {
        shot.file(folder)
            .ok_or_else(|| format!("the media of \"{}\" is missing", shot.clip.name))
    };
    let source = match (timeline.canvas(), timeline.first_shot()) {
        (Some(canvas), _) => canvas,
        (None, Some(first)) => {
            let path = locate(&first)?;
            picture_size(&path).map_err(|error| format!("{}: {error}", first.clip.name))?
        }
        (None, None) => (1920, 1080),
    };
    let shrink = (longest.max(16) as f32 / source.0.max(source.1).max(1) as f32).min(1.0);
    let size = |side: u32| (side as f32 * shrink).round() as u32;
    let blank = FilmPicture::blank(size(source.0), size(source.1));
    let mut gatherer = Gatherer::new(timeline, &locate, &blank, false);
    let mut composer = Composer::new(timeline, &blank);
    let mut tables = GradeTables::default();
    for (index, frame) in frames.iter().enumerate() {
        let mut picture = blank.blank_like();
        let frame = (*frame).clamp(0, (timeline.duration() - 1).max(0));
        let mut ready = gatherer.gather(frame)?;
        grade_shots(&mut tables, &timeline.shots_at(frame), &mut ready);
        composer.draw(frame, &mut picture, &mut ready);
        drawn(index, &picture);
    }
    Ok(())
}

/// A clip's picture as it goes into a frame, before its colour is changed and it is laid there.
struct Ready {
    /// Of the film's size, or larger for a clip scaled up, so that it stays sharp.
    picture: FilmPicture,
    /// Where in that the clip's picture is; None when it has none.
    area: Option<[u32; 4]>,
}

/// What a frame's shots need of their clips, in the shots' order; None for words.
type ReadyShots = Vec<Option<Ready>>;

/// Whether a frame is a single clip's picture as it comes, which needs no laying over.
fn is_plain(shots: &[Shot]) -> bool {
    shots.len() == 1
        && shots[0].clip.media.title.is_none()
        && shots[0].framing.is_identity()
        && shots[0].reveal.is_full()
}

/// Reads the clips' pictures for a timeline's frames, one frame after another, keeping the
/// clips open for the frames after.
struct Gatherer<'a> {
    timeline: &'a Timeline,
    locate: &'a (dyn Fn(&Shot) -> Result<PathBuf, String> + Sync),
    /// Whether clips are decoded on the graphics card where they can be.
    hardware: bool,
    /// By the clips a picture is seen through, the one used last at the end: each clip reads
    /// its media from front to back.
    readers: Vec<(Vec<ClipId>, ClipReader)>,
    /// One like the film's.
    like: FilmPicture,
    /// Pictures done with, to read into again.
    spares: Vec<FilmPicture>,
}

impl<'a> Gatherer<'a> {
    fn new(
        timeline: &'a Timeline,
        locate: &'a (dyn Fn(&Shot) -> Result<PathBuf, String> + Sync),
        like: &FilmPicture,
        hardware: bool,
    ) -> Self {
        Self { timeline, locate, hardware, readers: Vec::new(), like: like.blank_like(), spares: Vec::new() }
    }

    /// Takes back a picture done with.
    fn give_back(&mut self, picture: FilmPicture) {
        if self.spares.len() < MOST_SPARES {
            self.spares.push(picture);
        }
    }

    fn spare(&mut self, size: (u32, u32)) -> FilmPicture {
        match self.spares.iter().position(|spare| spare.size() == size) {
            Some(place) => self.spares.swap_remove(place),
            None => self.like.blank_sized(size.0, size.1),
        }
    }

    /// The pictures for frame `index`. Clips on top of each other are read at the same time.
    fn gather(&mut self, index: i64) -> Result<ReadyShots, String> {
        let timeline = self.timeline;
        let shots = timeline.shots_at(index);
        let plain = is_plain(&shots);
        let film_size = self.like.size();
        let (locate, hardware) = (self.locate, self.hardware);
        // Each clip's reader, open already or to be opened, and one picture to start with.
        let mut jobs = Vec::new();
        for (place, shot) in shots.iter().enumerate() {
            if shot.clip.media.title.is_none() {
                let open = self.readers.iter().position(|(key, _)| *key == shot.key);
                let reader = open.map(|open| self.readers.remove(open).1);
                jobs.push((place, shot, reader));
            }
        }
        let opened: Vec<_> = thread::scope(|scope| {
            let opening: Vec<_> = jobs
                .into_iter()
                .map(|(place, shot, reader)| {
                    let open = move || -> Result<ClipReader, String> {
                        let path = locate(shot)?;
                        timed(Work::Open, || ClipReader::open(&path, hardware))
                            .map_err(|error| format!("{}: {error}", shot.clip.name))
                    };
                    let reader = match reader {
                        Some(reader) => Ok(reader),
                        None => Err(scope.spawn(open)),
                    };
                    (place, shot, reader)
                })
                .collect();
            opening
                .into_iter()
                .map(|(place, shot, reader)| {
                    let reader = reader.or_else(|opening| {
                        opening.join().unwrap_or_else(|_| Err("opening a clip failed".to_string()))
                    });
                    reader.map(|reader| (place, shot, reader))
                })
                .collect::<Result<Vec<_>, String>>()
        })?;
        let mut jobs = Vec::new();
        for (place, shot, reader) in opened {
            let larger = if plain { None } else { larger_than_fitted(&shot.framing, film_size, reader.size()) };
            let picture = self.spare(larger.unwrap_or(film_size));
            jobs.push((place, shot, reader, picture));
        }
        let read = |shot: &Shot, reader: &mut ClipReader, picture: &mut FilmPicture| {
            // Past the end of its media a clip shows its last picture.
            reader
                .draw_with(shot.media_frame.max(0) as u64, picture, shot.framing.2.see_through)
                .map_err(|error| format!("{}: {error}", shot.clip.name))?;
            if plain {
                // Nothing under it but black: what it leaves see-through shows that.
                picture.flatten();
            }
            Ok::<_, String>(reader.drawn_area())
        };
        let mut ready: ReadyShots = shots.iter().map(|_| None).collect();
        let areas: Vec<Result<Option<[u32; 4]>, String>> = thread::scope(|scope| {
            // The last on this thread: mostly there is only one.
            let last = jobs.len().saturating_sub(1);
            let (others, last) = jobs.split_at_mut(last);
            let others: Vec<_> = others
                .iter_mut()
                .map(|(_, shot, reader, picture)| scope.spawn(|| read(shot, reader, picture)))
                .collect();
            let last = last.iter_mut().map(|(_, shot, reader, picture)| read(shot, reader, picture));
            let last: Vec<_> = last.collect();
            let others = others.into_iter().map(|other| {
                other.join().unwrap_or_else(|_| Err("reading a clip failed".to_string()))
            });
            others.chain(last).collect()
        });
        for ((place, shot, reader, picture), area) in jobs.into_iter().zip(areas) {
            ready[place] = Some(Ready { picture, area: area? });
            self.readers.push((shot.key.clone(), reader));
        }
        // The one used last is at the end.
        let open = OPEN_READERS.max(shots.len());
        let over = self.readers.len().saturating_sub(open);
        self.readers.drain(..over);
        Ok(ready)
    }
}

/// Changes the colour of a frame's pictures, and applies their filters, worked out here as the
/// viewer works them on the GPU.
fn grade_shots(tables: &mut GradeTables, shots: &[Shot], ready: &mut ReadyShots) {
    if is_plain(shots) {
        return;
    }
    for (shot, ready) in shots.iter().zip(ready) {
        let grade = shot.framing.1;
        let Some(Ready { picture, area: Some(area) }) = ready else {
            continue;
        };
        if grade.is_neutral() {
            continue;
        }
        let seen_at = shot.framing.2.steadied().and_then(|steady| Affine(steady.turned).inverse());
        timed(Work::Grade, || {
            let only_colors = grade.blur_radius(area[3]) < 0.5 && grade.sharpen <= 0.0 && grade.vignette <= 0.0;
            let table = if only_colors { tables.of(grade) } else { None };
            if table.is_some_and(|table| picture.recolor(*area, table, &grade.coloring())) {
                return;
            }
            let sharpen = |y: f32, around: f32| grade.sharpened(y, around);
            picture.adjust(
                *area,
                grade.blur_radius(area[3]),
                (grade.sharpen > 0.0).then_some(&sharpen as &dyn Fn(f32, f32) -> f32),
                &grade.coloring(),
                &|x, y| {
                    // Darker towards the corners as seen, not as recorded.
                    let [x, y] = seen_at.map_or([x, y], |back| back.apply([x, -y]));
                    grade.vignette_at(x, y)
                },
            );
        });
    }
}

/// Lays a timeline's frames together from their clips' pictures and the words it draws, which
/// it keeps for the frames after.
struct Composer<'a> {
    timeline: &'a Timeline,
    /// Text clips' words, drawn once each, with how much of each pixel they cover and, once
    /// asked for, how far each is from the edge of the letters; the one used last at the end.
    titles: Vec<DrawnTitle>,
    film_size: (u32, u32),
    /// Shapes that reveal a picture are drawn in a frame this many times as wide as high.
    aspect: f32,
    /// A pixel's height, as a share of the frame's.
    pixel: f32,
}

impl<'a> Composer<'a> {
    /// One drawing pictures like `like`.
    fn new(timeline: &'a Timeline, like: &FilmPicture) -> Self {
        let film_size = like.size();
        Self {
            timeline,
            titles: Vec::new(),
            film_size,
            aspect: film_size.0 as f32 / film_size.1.max(1) as f32,
            pixel: 1.0 / film_size.1.max(1) as f32,
        }
    }

    /// Draws frame `index` into `picture`, from its clips' pictures.
    fn draw(&mut self, index: i64, picture: &mut FilmPicture, ready: &mut ReadyShots) {
        let timeline = self.timeline;
        let shots = timeline.shots_at(index);
        if is_plain(&shots) {
            // As it is: the one goes in the place of the other.
            if let Some(Some(ready)) = ready.first_mut() {
                std::mem::swap(picture, &mut ready.picture);
            }
            return;
        }
        let (film_size, aspect, pixel) = (self.film_size, self.aspect, self.pixel);
        // Where nothing plays the film is black, and layers go over black; unless the lowest
        // covers all of it anyway.
        let covered = shots.first().zip(ready.first()).is_some_and(|(shot, ready)| {
            ready.as_ref().is_some_and(|ready| {
                shot.framing.is_identity()
                    && shot.reveal.is_full()
                    && !ready.picture.is_see_through()
                    && ready.area == Some([0, 0, film_size.0 & !1, film_size.1 & !1])
            })
        });
        if !covered {
            timed(Work::Clear, || picture.clear());
        }
        for (shot, ready) in shots.iter().zip(ready) {
            let clip = shot.clip;
            if let Some(title) = &clip.media.title {
                // Words moving by their animators are drawn afresh for each frame; still ones
                // once.
                let posed = shot.pose.as_ref().filter(|pose| !pose.is_rest());
                let mut fresh: Option<DrawnTitle> = None;
                let entry = match posed {
                    Some(pose) => {
                        let drawn = timed(Work::Words, || draw_posed_title(title, film_size, Some(pose)));
                        let mut drawn_picture = picture.blank_like();
                        let alpha = drawn.alpha.clone();
                        drawn_picture.fill(&drawn.luma, &drawn.chroma, drawn.alpha);
                        fresh.insert((title.clone(), drawn_picture, alpha, None))
                    }
                    None => {
                        let titles = &mut self.titles;
                        match titles.iter().position(|(drawn, ..)| drawn == title) {
                            Some(place) => {
                                let used = titles.remove(place);
                                titles.push(used);
                            }
                            None => {
                                let drawn = timed(Work::Words, || draw_title(title, film_size));
                                let mut drawn_picture = picture.blank_like();
                                let alpha = drawn.alpha.clone();
                                drawn_picture.fill(&drawn.luma, &drawn.chroma, drawn.alpha);
                                titles.push((title.clone(), drawn_picture, alpha, None));
                                if titles.len() > DRAWN_TITLES {
                                    titles.remove(0);
                                }
                            }
                        }
                        titles.last_mut().expect("just drawn or put back")
                    }
                };
                let (_, words, alpha, field) = entry;
                let area = [0, 0, film_size.0 & !1, film_size.1 & !1];
                let corners = shot.framing.corners(film_size, (area[2], area[3])).0;
                let opacity = shot.framing.opacity() * shot.reveal.fade;
                let (mask, wash) = (shot.reveal.mask, shot.reveal.wash);
                let shown = |x: f32, y: f32| mask.map_or(1.0, |mask| mask.seen([x, y], aspect));
                let shown = mask.is_some().then_some(&shown as &(dyn Fn(f32, f32) -> f32 + Sync));
                let wash = wash.map(|wash| (wash.color, wash.amount));
                let (width, height) = (film_size.0 as usize, film_size.1 as usize);
                let styled = shot.framing.2.has_edges();
                if shot.framing.2.style.backdrop.on
                    && let Some(block) = Block::of(title, film_size, shot.pose.as_ref())
                {
                    let shape = Shape { placement: Affine(corners), aspect, field: None, content: None };
                    timed(Work::Style, || {
                        paint_backdrop(picture, &shot.framing.2.style.backdrop, &block, &shape, opacity, shown, wash);
                    });
                }
                let hides = title.plate.and_then(|plate| plate.hides);
                let field = (styled || hides.is_some()).then(|| {
                    &*field.get_or_insert_with(|| {
                        timed(Work::Distances, || {
                            let content = content_box(alpha, width, height);
                            (title_distances(title, alpha, width, height), content)
                        })
                    })
                });
                let shape = Shape {
                    placement: Affine(corners),
                    aspect,
                    field: field.map(|(field, _)| (field.as_slice(), width, height)),
                    content: field.and_then(|(_, content)| *content),
                };
                if styled {
                    timed(Work::Style, || paint_style(picture, &shot.framing.2, &shape, opacity, shown, pixel, true));
                }
                match hides {
                    Some(hide) => {
                        let bounds = shape.bounds(2.0 * pixel);
                        let seen = |x: f32, y: f32| {
                            let inside = (0.5 - shape.distance([x, y]) / pixel).clamp(0.0, 1.0);
                            inside * opacity * shown.map_or(1.0, |shown| shown(x, y))
                        };
                        timed(Work::Lay, || {
                            picture.hide(hide.size, hide.way == HideWay::Blur, bounds, &seen);
                            if let Some((color, amount)) = wash.filter(|(_, amount)| *amount > 0.0) {
                                picture.paint(color, bounds, &|x, y| amount * seen(x, y));
                            }
                        });
                    }
                    None => timed(Work::Lay, || picture.lay_over(words, area, corners, opacity, shown, wash)),
                }
                if styled {
                    timed(Work::Style, || paint_style(picture, &shot.framing.2, &shape, opacity, shown, pixel, false));
                }
                continue;
            }
            if let Some(Ready { picture: layer, area: Some(area) }) = ready {
                let area = *area;
                let corners = shot.framing.corners(film_size, (area[2], area[3])).0;
                let opacity = shot.framing.opacity() * shot.reveal.fade;
                let (mask, wash) = (shot.reveal.mask, shot.reveal.wash);
                let shown = |x: f32, y: f32| mask.map_or(1.0, |mask| mask.seen([x, y], aspect));
                let shown = mask.is_some().then_some(&shown as &(dyn Fn(f32, f32) -> f32 + Sync));
                let wash = wash.map(|wash| (wash.color, wash.amount));
                let styled = shot.framing.2.has_edges();
                let shape = Shape {
                    placement: Affine(corners),
                    aspect,
                    field: None,
                    content: None,
                };
                if styled {
                    timed(Work::Style, || paint_style(picture, &shot.framing.2, &shape, opacity, shown, pixel, true));
                }
                timed(Work::Lay, || match shot.framing.2.steadied() {
                    Some(steady) => {
                        let bent = steady.bent();
                        let bent = bent.as_deref().map(|places| (places, BENT.0, BENT.1));
                        let held = Held { turned: steady.turned, bent };
                        picture.lay_steady_over(layer, area, corners, opacity, shown, wash, held);
                    }
                    None => picture.lay_over(layer, area, corners, opacity, shown, wash),
                });
                if styled {
                    timed(Work::Style, || paint_style(picture, &shot.framing.2, &shape, opacity, shown, pixel, false));
                }
            }
        }
    }
}

/// Words drawn for the film: what they say, their picture, how much of each pixel they cover,
/// and once asked for, how far each pixel is from the letters' edge and where the letters lie.
type DrawnTitle = (Title, FilmPicture, Vec<u8>, Option<(Vec<f32>, Option<[f32; 4]>)>);

/// Paints the box behind words, whose picture is placed as `shape` is, as the viewer draws it: as
/// a shape in one colour, under everything else of theirs.
fn paint_backdrop(
    picture: &mut FilmPicture,
    backdrop: &cannotcut_timeline::Backdrop,
    block: &Block,
    shape: &Shape,
    seen: f32,
    shown: Option<&(dyn Fn(f32, f32) -> f32 + Sync)>,
    wash: Option<([f32; 3], f32)>,
) {
    let Some((plate, opacity)) = block.backdrop(backdrop, shape.aspect) else {
        return;
    };
    let (width, height) = picture.size();
    let (wide, high) = (width as f32, height as f32);
    let pixel = 1.0 / high.max(1.0);
    let share = shape.pixel_share(width as usize, height as usize);
    let mut color = backdrop.color.map(|channel| f32::from(channel) / 255.0);
    if let Some((to, amount)) = wash {
        color = std::array::from_fn(|channel| color[channel] + (to[channel] - color[channel]) * amount);
    }
    let covers = Shape { content: Some([-plate.width, -plate.height, plate.width, plate.height]), ..*shape };
    picture.paint(color, covers.bounds(2.0 * pixel), &|x, y| {
        let Some([across, up]) = shape.picture_point([x, y]) else {
            return 0.0;
        };
        let at = [across * wide / 2.0, -up * high / 2.0];
        let distance = plate.distance(at, plate.width * wide, plate.height * high) * share;
        (0.5 - distance / pixel).clamp(0.0, 1.0) * opacity * seen * shown.map_or(1.0, |shown| shown(x, y))
    });
}

/// Paints a picture's drop shadow and outline under where it is laid (with `under`), or its
/// inner shadow and inner line over it, as the viewer's shader draws them. `seen` is how much
/// of the picture shows (its opacity, and its fade while a transition brings it in); `shown`
/// what a transition's shape lets through at each point; `pixel` a pixel's height as a share of
/// the frame's.
fn paint_style(
    picture: &mut FilmPicture,
    drawn: &Drawn,
    shape: &Shape,
    seen: f32,
    shown: Option<&(dyn Fn(f32, f32) -> f32 + Sync)>,
    pixel: f32,
    under: bool,
) {
    let style = &drawn.style;
    let shown = |x: f32, y: f32| seen * shown.map_or(1.0, |shown| shown(x, y));
    let color = |rgb: [u8; 3]| rgb.map(|channel| f32::from(channel) / 255.0);
    let soft = |low: f32, high: f32, value: f32| {
        if high <= low {
            return if value >= high { 1.0 } else { 0.0 };
        }
        let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    // How much of the shape covers a point, its edge a pixel wide.
    let inside = |distance: f32| (0.5 - distance / pixel).clamp(0.0, 1.0);
    let shadow_offset = |angle: f32, distance: f32| shadow_offset(angle, distance, shape.aspect);
    if under {
        let shadow = &style.shadow;
        if shadow.on && shadow.opacity > 0.0 {
            let [dx, dy] = shadow_offset(drawn.shadow_angle, shadow.distance);
            let [left, bottom, right, top] = shape.bounds(shadow.radius + shadow.blur + pixel);
            let bounds = [left + dx, bottom + dy, right + dx, top + dy];
            let (radius, blur) = (shadow.radius, shadow.blur);
            picture.paint(color(shadow.color), bounds, &|x, y| {
                let distance = shape.distance([x - dx, y - dy]);
                let solid = 1.0 - soft(radius - blur / 2.0, radius + blur / 2.0 + pixel, distance);
                shadow.opacity * solid * shown(x, y)
            });
        }
        let outline = &style.outline;
        if outline.on && outline.opacity > 0.0 && outline.width > 0.0 {
            let width = outline.width;
            picture.paint(color(outline.color), shape.bounds(width + pixel), &|x, y| {
                let distance = shape.distance([x, y]);
                let within = 1.0 - soft(width - pixel / 2.0, width + pixel / 2.0, distance);
                outline.opacity * within * (1.0 - inside(distance)) * shown(x, y)
            });
        }
    } else {
        let shadow = &style.inner_shadow;
        if shadow.on && shadow.opacity > 0.0 {
            let [dx, dy] = shadow_offset(drawn.inner_shadow_angle, shadow.distance);
            let (radius, blur) = (shadow.radius, shadow.blur);
            picture.paint(color(shadow.color), shape.bounds(pixel), &|x, y| {
                let covered = inside(shape.distance([x, y]));
                if covered <= 0.0 {
                    return 0.0;
                }
                let moved = shape.distance([x - dx, y - dy]);
                let dark = soft(-radius - blur / 2.0, -radius + blur / 2.0 + pixel, moved);
                shadow.opacity * dark * covered * shown(x, y)
            });
        }
        let line = &style.inner_line;
        if line.on && line.opacity > 0.0 && line.width > 0.0 {
            let width = line.width;
            picture.paint(color(line.color), shape.bounds(pixel), &|x, y| {
                let distance = shape.distance([x, y]);
                let near = soft(-width - pixel / 2.0, -width + pixel / 2.0, distance);
                line.opacity * near * inside(distance) * shown(x, y)
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cannotcut_timeline::Transform;

    #[test]
    fn a_clip_scaled_up_is_read_as_large_as_it_is_seen() {
        let scaled = |scale: f32| {
            let transform = Transform { scale_x: scale, scale_y: scale, ..Transform::IDENTITY };
            Framing(vec![transform], Grade::NEUTRAL, Drawn::default())
        };
        let (portrait, uhd) = ((1080, 1920), (3840, 2160));
        // Fitted inside, or smaller, as large as the film needs.
        assert_eq!(larger_than_fitted(&scaled(1.0), portrait, uhd), None);
        assert_eq!(larger_than_fitted(&scaled(0.4), portrait, uhd), None);
        // Filling a portrait film: 3.16 times as large, read a step above that.
        assert_eq!(larger_than_fitted(&scaled(3.16), portrait, uhd), Some((3510, 1968)));
        // Never larger than it was recorded, nor when that is no larger than it fits.
        assert_eq!(larger_than_fitted(&scaled(5.0), portrait, uhd), Some(uhd));
        assert_eq!(larger_than_fitted(&scaled(2.0), (1920, 1080), (1920, 1080)), None);
    }

    #[test]
    fn a_grade_gets_its_table_the_second_time_it_is_met() {
        let mut tables = GradeTables::default();
        let steady = Grade { saturation: 1.2, ..Grade::NEUTRAL };
        assert!(tables.of(steady).is_none());
        assert_eq!(tables.of(steady).unwrap().len(), 1 << 24);
        // Another clip whose colour changes with every frame never gets one, and leaves the
        // steady clip's alone.
        for frame in 0..10 {
            let changing = Grade { exposure: 0.1 * (frame + 1) as f32, ..Grade::NEUTRAL };
            assert!(tables.of(changing).is_none());
            assert!(tables.of(steady).is_some());
        }
        assert_eq!(tables.0.len(), GRADE_TABLES);
        assert_eq!(tables.0.iter().filter(|(_, table)| table.is_some()).count(), 1);
    }
}
