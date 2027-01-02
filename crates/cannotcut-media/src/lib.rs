//! Media access for cannotcut: opening clips and decoding pictures for interactive scrubbing.
//!
//! Scrubbing works straight from the source file, without proxies. A [`Scrubber`] owns a decode
//! thread that always chases the most recent request: after a seek it first shows the keyframe it
//! landed on, then keeps decoding towards the requested frame unless a newer request arrives.
//!
//! An [`AudioReader`] gives the sound of a file, resampled for playback, and a [`FilmWriter`]
//! encodes a finished film, its pictures drawn by [`ClipReader`]s.

mod audio;
mod export;
mod gate;
mod resize;
mod session;
mod shake;
mod spread;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub use audio::{AudioReader, CHANNELS, Waveform};
pub use export::{png, 
    AUDIO_BIT_RATE, ClipReader, FilmFormat, FilmPicture, Held, FilmWriter, MediaFacts, fit, picture_size,
    probe,
};
pub use shake::{Measured, measure_shake};
pub mod timing;
pub use spread::{give_way, spread};
use gate::Gate;
mod turned;
use session::{Converted, Session};
use ffmpeg_next as ffmpeg;

/// How many frames behind the playhead are decoded ahead of need, for stepping backwards.
const LOOKBEHIND_FRAMES: u64 = 48;
/// A request at most this many frames behind the previous one counts as stepping backwards.
const STEP_BACK_REACH: u64 = 8;
/// How long the playhead must rest before the frames behind it are decoded.
const SETTLE_TIME: Duration = Duration::from_millis(150);
/// How long a scrubber told to rest waits for another request before it lets go of its decoder.
/// Coming back sooner, as when stepping to and fro across a cut, finds everything as it was.
const REST_DELAY: Duration = Duration::from_secs(6);
/// How many of the frames just played are kept while playing. Playback never looks back; these
/// make the first steps back after a pause instant, and the rest come in when it settles (see
/// [`Worker::look_behind`]).
const PLAYING_CACHE_FRAMES: usize = 12;
/// Files being opened or closed down at once. Enough for the layers at a cut to open side by
/// side; scrubbing on across more clips than that skips those already passed.
static OPENING: Gate = Gate::new(4);

/// How long a file that is refused is tried again for.
const REFUSED_FOR: Duration = Duration::from_millis(2500);

/// Said of a file that was still refused after that.
pub const IN_USE: &str = "another program may be using it";

/// Opens a media file. One just recorded or copied can be refused for a moment, while another
/// program (a virus scanner, say) has it to itself: it is tried again until it is let go of.
pub(crate) fn open_input(path: &Path) -> Result<ffmpeg::format::context::Input, Error> {
    let started = Instant::now();
    let mut pause = Duration::from_millis(30);
    loop {
        let error = match ffmpeg::format::input(path) {
            Ok(input) => return Ok(input),
            Err(error) => error,
        };
        let refused = matches!(error, ffmpeg::Error::Other { errno } if errno == ffmpeg::error::EACCES || errno == ffmpeg::error::EBUSY);
        if !refused {
            return Err(Error::new("open clip", error));
        }
        if started.elapsed() >= REFUSED_FOR {
            return Err(Error(format!("open clip: {error} ({IN_USE})")));
        }
        thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(300));
    }
}

#[derive(Debug)]
pub struct Error(String);

impl Error {
    fn new(context: &str, cause: impl fmt::Display) -> Self {
        Self(format!("{context}: {cause}"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ratio {
    pub num: i32,
    pub den: i32,
}

/// The form pictures are delivered in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// Converted to RGB on the decode thread; any viewer can show it.
    Rgba,
    /// The planes as they are cached, for a viewer that converts on the GPU. Skips the
    /// conversion and hands over 1.5 bytes per pixel instead of 4.
    Yuv,
}

/// The matrix that turns a clip's YUV samples into RGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Matrix {
    Bt601,
    Bt709,
    Bt2020,
}

/// How a clip's YUV samples map to RGB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    pub matrix: Matrix,
    /// Samples use the whole 0 to 255 range instead of 16 to 235 (240 for chroma).
    pub full_range: bool,
}

/// Rows are packed: no padding between them.
pub enum Pixels {
    Rgba(Vec<u8>),
    /// 4:2:0 YUV: a full-size luma plane, and a plane half as wide and high holding a (Cb, Cr)
    /// pair per sample.
    Nv12 {
        luma: Vec<u8>,
        chroma: Vec<u8>,
        colors: Colors,
        /// How much of each pixel is seen, as big as `luma`, for a clip whose pictures have
        /// see-through parts (a MOV with alpha, say); None when all of every pixel is.
        alpha: Option<Vec<u8>>,
    },
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Decode on the GPU when the codec and driver allow it.
    pub hardware: bool,
    /// What pictures look like until [`Scrubber::set_output`] says otherwise.
    pub output: Output,
    /// Pictures are scaled down to fit inside this size; they are never scaled up. A viewer
    /// that knows its size on screen sets it with [`Scrubber::set_max_preview`].
    pub max_preview: (u32, u32),
    /// Memory for pictures of frames near the playhead, which makes revisiting them instant.
    pub cache_bytes: usize,
    /// What a resting scrubber keeps of those: the pictures nearest where it was last asked for
    /// ([`Scrubber::rest`]).
    pub resting_cache_bytes: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            hardware: true,
            output: Output::Rgba,
            max_preview: (1280, 720),
            cache_bytes: 256 * 1024 * 1024,
            resting_cache_bytes: 8 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ClipInfo {
    /// Its pictures have see-through parts: an alpha channel.
    pub has_alpha: bool,
    pub path: PathBuf,
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub frame_rate: Ratio,
    pub frame_count: u64,
    /// Zero when the container carries no seek index.
    pub keyframe_count: usize,
    /// Name of the hardware decoder that was set up, if any.
    pub hardware: Option<&'static str>,
}

pub struct Picture {
    pub request: u64,
    pub requested_frame: u64,
    /// The frame this picture actually shows.
    pub frame: u64,
    /// False for the keyframe shown right after a seek, while the requested frame is still being
    /// decoded.
    pub exact: bool,
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
    pub timing: Timing,
}

#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// Time from the request being made to this picture being handed to the sink.
    pub latency: Duration,
    pub convert: Duration,
    pub seeked: bool,
    pub frames_decoded: u32,
    /// The picture was already in the cache; nothing was decoded for it.
    pub cached: bool,
    pub hardware: bool,
}

pub enum Event {
    Opened(ClipInfo),
    Picture(Picture),
    Failed(String),
}

struct Request {
    id: u64,
    frame: u64,
    output: Output,
    max_preview: (u32, u32),
    playing: bool,
    at: Instant,
}

#[derive(Default)]
struct Slot {
    pending: Option<Request>,
    /// Asked to rest, and not asked for a picture since.
    rest: bool,
    closed: bool,
}

/// Holds only the newest request; older ones are overwritten before the decoder ever sees them.
#[derive(Default)]
struct Mailbox {
    slot: Mutex<Slot>,
    arrived: Condvar,
}

impl Mailbox {
    fn post(&self, request: Request) {
        let mut slot = self.slot.lock().expect("mailbox lock poisoned");
        slot.pending = Some(request);
        slot.rest = false;
        self.arrived.notify_one();
    }

    fn rest(&self) {
        self.slot.lock().expect("mailbox lock poisoned").rest = true;
        self.arrived.notify_one();
    }

    fn rest_wanted(&self) -> bool {
        self.slot.lock().expect("mailbox lock poisoned").rest
    }

    fn close(&self) {
        self.slot.lock().expect("mailbox lock poisoned").closed = true;
        self.arrived.notify_one();
    }

    fn take(&self) -> Option<Request> {
        self.slot.lock().expect("mailbox lock poisoned").pending.take()
    }

    /// Blocks until a request arrives or the scrubber is asked to rest.
    fn wait(&self) -> Woken {
        let mut slot = self.slot.lock().expect("mailbox lock poisoned");
        loop {
            if slot.closed {
                return Woken::Closed;
            }
            if let Some(request) = slot.pending.take() {
                return Woken::Request(request);
            }
            if slot.rest {
                slot.rest = false;
                return Woken::Rest;
            }
            slot = self.arrived.wait(slot).expect("mailbox lock poisoned");
        }
    }

    /// Blocks until a request arrives or `quiet` passes without one.
    fn wait_for(&self, quiet: Duration) -> Waited {
        let deadline = Instant::now() + quiet;
        let mut slot = self.slot.lock().expect("mailbox lock poisoned");
        loop {
            if slot.closed {
                return Waited::Closed;
            }
            if let Some(request) = slot.pending.take() {
                return Waited::Request(request);
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Waited::Quiet;
            };
            slot = self
                .arrived
                .wait_timeout(slot, remaining)
                .expect("mailbox lock poisoned")
                .0;
        }
    }

    fn is_closed(&self) -> bool {
        self.slot.lock().expect("mailbox lock poisoned").closed
    }
}

enum Woken {
    Request(Request),
    Rest,
    Closed,
}

enum Waited {
    Request(Request),
    Quiet,
    Closed,
}

pub struct Scrubber {
    mailbox: Arc<Mailbox>,
    next_request: u64,
    output: Output,
    max_preview: (u32, u32),
    playing: bool,
}

impl Scrubber {
    /// Starts a decode thread for `path` and returns without waiting for the file to open; the
    /// result arrives as [`Event::Opened`] or [`Event::Failed`]. `sink` is called on the decode
    /// thread, so it should only hand the event off.
    pub fn open(
        path: &Path,
        options: Options,
        mut sink: impl FnMut(Event) + Send + 'static,
    ) -> Result<Self, Error> {
        let mailbox = Arc::new(Mailbox::default());
        thread::Builder::new()
            .name("cannotcut-scrub".to_string())
            .spawn({
                let mailbox = mailbox.clone();
                let path = path.to_path_buf();
                // FFmpeg contexts are created and used on this thread only.
                move || {
                    // By its turn the clip may have been scrubbed past: then it is never opened.
                    let Some(opening) = OPENING.enter(|| mailbox.is_closed()) else {
                        return;
                    };
                    match Session::open(&path, options) {
                        Ok(session) => {
                            drop(opening);
                            sink(Event::Opened(session.info().clone()));
                            let mut worker = Worker::new(session, mailbox, Box::new(sink), options);
                            worker.run();
                            // Freeing the decoder and its pictures takes a moment.
                            let _closing = OPENING.push_in();
                            drop(worker);
                        }
                        Err(error) => sink(Event::Failed(error.to_string())),
                    }
                }
            })
            .map_err(|error| Error::new("start decode thread", error))?;
        Ok(Self {
            mailbox,
            next_request: 0,
            output: options.output,
            max_preview: options.max_preview,
            playing: false,
        })
    }

    /// Changes the form of the pictures for requests made from now on.
    pub fn set_output(&mut self, output: Output) {
        self.output = output;
    }

    /// Changes the size pictures are fitted inside, for requests made from now on. Pictures
    /// cached at another size are dropped, and decoded again when asked for.
    pub fn set_max_preview(&mut self, max: (u32, u32)) {
        self.max_preview = max;
    }

    /// Says whether the requests made from now on are for playback, which asks for each frame
    /// once, in order: then only the last few frames are cached.
    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
    }

    /// Lets go of the decoder and most cached pictures once no request has come for a moment,
    /// for a clip that is off screen but may be back soon. The next request takes it up again,
    /// from a seek.
    pub fn rest(&self) {
        self.mailbox.rest();
    }

    /// Asks for `frame`, replacing any request the decoder has not started on yet.
    pub fn request(&mut self, frame: u64) -> u64 {
        self.next_request += 1;
        self.mailbox.post(Request {
            id: self.next_request,
            frame,
            output: self.output,
            max_preview: self.max_preview,
            playing: self.playing,
            at: Instant::now(),
        });
        self.next_request
    }
}

impl Drop for Scrubber {
    fn drop(&mut self) {
        // The decode thread notices between frames and exits by itself; waiting for it here would
        // stall whoever drops the scrubber, usually the UI.
        self.mailbox.close();
        OPENING.recheck();
    }
}

enum Served {
    Done,
    Superseded(Request),
}

/// What it took to produce a picture.
#[derive(Clone, Copy, Default)]
struct Work {
    seeked: bool,
    frames_decoded: u32,
    cached: bool,
}

struct Worker {
    session: Session,
    mailbox: Arc<Mailbox>,
    sink: Box<dyn FnMut(Event) + Send>,
    /// Frame of the request served before the current one.
    previous: Option<u64>,
    /// Where the playhead came to rest: the timestamp whose exact frame was last delivered.
    rested_at: Option<i64>,
    resting_cache_bytes: usize,
}

impl Worker {
    fn new(
        session: Session,
        mailbox: Arc<Mailbox>,
        sink: Box<dyn FnMut(Event) + Send>,
        options: Options,
    ) -> Self {
        Self {
            session,
            mailbox,
            sink,
            previous: None,
            rested_at: None,
            resting_cache_bytes: options.resting_cache_bytes,
        }
    }

    fn run(&mut self) {
        let mut next = None;
        loop {
            let request = match next.take() {
                Some(request) => request,
                None => match self.mailbox.wait() {
                    Woken::Request(request) => request,
                    Woken::Closed => return,
                    Woken::Rest => match self.mailbox.wait_for(REST_DELAY) {
                        Waited::Request(request) => request,
                        Waited::Closed => return,
                        Waited::Quiet => {
                            self.session.rest(self.resting_cache_bytes);
                            self.rested_at = None;
                            continue;
                        }
                    },
                },
            };
            match self.serve(&request) {
                Ok(Served::Superseded(newer)) => {
                    next = Some(newer);
                    continue;
                }
                Ok(Served::Done) => {}
                Err(error) => {
                    (self.sink)(Event::Failed(error.to_string()));
                    continue;
                }
            }
            // Looking behind moves the decoder, which would slow down a drag that is still going
            // on, so it waits until the playhead has been still for a moment.
            match self.mailbox.wait_for(SETTLE_TIME) {
                Waited::Request(request) => next = Some(request),
                Waited::Closed => return,
                // A scrubber about to rest has no use for the frames behind.
                Waited::Quiet if self.mailbox.rest_wanted() => {}
                Waited::Quiet => match self.look_behind() {
                    Ok(interrupted_by) => next = interrupted_by,
                    Err(error) => (self.sink)(Event::Failed(error.to_string())),
                },
            }
        }
    }

    /// Decodes the frames just behind the resting playhead into the cache, so that stepping
    /// backwards from here is instant. Returns the request that interrupted it, if any.
    fn look_behind(&mut self) -> Result<Option<Request>, Error> {
        let Some(start) = self
            .rested_at
            .and_then(|rested_at| self.session.remembered_start(rested_at))
        else {
            return Ok(None);
        };
        let before = start - 1;
        if before < self.session.start() || self.session.remembers(before) {
            return Ok(None);
        }
        let keep_from = self.session.frames_before(start, LOOKBEHIND_FRAMES);
        if !self.session.seek(before)? {
            return Ok(None);
        }
        loop {
            if self.session.position().is_some_and(|pts| pts >= keep_from) {
                self.session.remember()?;
            }
            if self.session.reached(before) || self.mailbox.is_closed() {
                return Ok(None);
            }
            if let Some(request) = self.mailbox.take() {
                return Ok(Some(request));
            }
            if !self.session.advance()? {
                return Ok(None);
            }
        }
    }

    fn serve(&mut self, request: &Request) -> Result<Served, Error> {
        let target = self.session.frame_to_pts(request.frame);
        let stepping_back = self.previous.is_some_and(|previous| {
            request.frame < previous && previous - request.frame <= STEP_BACK_REACH
        });
        self.previous = Some(request.frame);
        self.rested_at = None;
        self.session.set_max_preview(request.max_preview);
        self.session.set_focus(target);
        self.session
            .set_frame_limit(request.playing.then_some(PLAYING_CACHE_FRAMES));

        let started = Instant::now();
        if let Some(converted) = self.session.recall(target, request.output)? {
            let work = Work {
                cached: true,
                ..Work::default()
            };
            self.send(request, converted, true, started.elapsed(), work);
            self.rested_at = Some(target);
            return Ok(Served::Done);
        }

        // When stepping backwards, the frames just before the target are the ones asked for next,
        // and they pass through the decoder on the way to it: keep them.
        let keep_from = stepping_back.then(|| self.session.frames_before(target, LOOKBEHIND_FRAMES));
        let mut seeked = false;
        let mut decoded = 0;
        if !self.session.shows(target) {
            if self.session.needs_seek(target) {
                if !self.session.seek(target)? {
                    return Ok(Served::Done);
                }
                seeked = true;
                decoded = 1;
            }
            // Every seek owes the viewer one picture, so fast dragging still shows keyframes.
            let mut preview_owed = seeked;
            // A seek leaves its keyframe decoded; otherwise the next frame is still to come.
            let mut frame_ready = seeked;
            loop {
                if !frame_ready {
                    if !self.session.advance()? {
                        // Ran off the end of the stream; there is nothing to show for this
                        // request.
                        return Ok(Served::Done);
                    }
                    decoded += 1;
                }
                frame_ready = false;
                if self.session.reached(target) {
                    break;
                }
                let work = Work {
                    seeked,
                    frames_decoded: decoded,
                    cached: false,
                };
                if preview_owed {
                    self.deliver(request, false, work)?;
                    preview_owed = false;
                } else if keep_from
                    .is_some_and(|from| self.session.position().is_some_and(|pts| pts >= from))
                {
                    self.session.remember()?;
                }
                if let Some(next) = self.mailbox.take() {
                    return Ok(Served::Superseded(next));
                }
                if self.mailbox.is_closed() {
                    return Ok(Served::Done);
                }
            }
        }
        let work = Work {
            seeked,
            frames_decoded: decoded,
            cached: false,
        };
        self.deliver(request, true, work)?;
        self.rested_at = Some(target);
        Ok(Served::Done)
    }

    /// Converts the decoder's current frame and hands it to the sink.
    fn deliver(&mut self, request: &Request, exact: bool, work: Work) -> Result<(), Error> {
        let started = Instant::now();
        let converted = self.session.picture(request.output)?;
        self.send(request, converted, exact, started.elapsed(), work);
        Ok(())
    }

    fn send(
        &mut self,
        request: &Request,
        converted: Converted,
        exact: bool,
        convert: Duration,
        work: Work,
    ) {
        (self.sink)(Event::Picture(Picture {
            request: request.id,
            requested_frame: request.frame,
            frame: converted.frame,
            exact,
            width: converted.width,
            height: converted.height,
            pixels: converted.pixels,
            timing: Timing {
                latency: request.at.elapsed(),
                convert,
                seeked: work.seeked,
                frames_decoded: work.frames_decoded,
                cached: work.cached,
                hardware: converted.hardware,
            },
        }));
    }
}

#[cfg(test)]
mod opening_tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_file_another_program_has_is_waited_for() {
        use std::os::windows::fs::OpenOptionsExt;
        let sound = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/cover.mp3");
        let path = std::env::temp_dir().join(format!("cannotcut-held-{}.bin", std::process::id()));
        std::fs::copy(sound, &path).unwrap();
        let holding = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        let let_go = thread::spawn(move || {
            thread::sleep(Duration::from_millis(400));
            drop(holding);
        });
        let started = Instant::now();
        let opened = crate::probe(&path);
        assert!(opened.is_ok(), "{opened:?}");
        assert!(started.elapsed() >= Duration::from_millis(300));
        let_go.join().unwrap();
        // Held for good, it says so; one that is not there is not waited for.
        let holding = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        assert!(crate::probe(&path).unwrap_err().to_string().contains(crate::IN_USE));
        drop(holding);
        std::fs::remove_file(&path).unwrap();
        let started = Instant::now();
        assert!(crate::probe(&path).is_err() && started.elapsed() < Duration::from_millis(300));
    }
}
