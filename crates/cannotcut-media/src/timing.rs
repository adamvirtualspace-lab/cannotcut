//! Where the time of an export goes: how long each kind of work took, added up. Kept only when
//! `CANNOTCUT_EXPORT_TIMES` is set; [`report`] says what it came to.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

macro_rules! work {
    ($($name:ident = $words:literal,)*) => {
        #[derive(Clone, Copy, Debug)]
        pub enum Work {
            $($name,)*
        }

        const NAMES: &[&str] = &[$($words,)*];
    };
}

// The stages work at once: only what is on the same one adds up.
work! {
    Open = "open clips",
    Read = "read files",
    Decode = "decode",
    Download = "copy from the graphics card",
    Scale = "convert and scale",
    Alpha = "see-through parts",
    Clear = "clear",
    Words = "draw words",
    Distances = "distances for shadows and lines",
    Style = "shadows and lines",
    Gathered = "= reading clips in all",
    Grade = "grade",
    Lay = "lay over",
    Drawn = "= laying together in all",
    Wait = "encoder waits for a picture",
    Encode = "encode and write pictures",
    Sound = "mix and encode sound",
    Whole = "= the export in all",
}

static SPENT: [AtomicU64; NAMES.len()] = [const { AtomicU64::new(0) }; NAMES.len()];
static TIMES: [AtomicU64; NAMES.len()] = [const { AtomicU64::new(0) }; NAMES.len()];

pub fn kept() -> bool {
    static KEPT: OnceLock<bool> = OnceLock::new();
    *KEPT.get_or_init(|| std::env::var_os("CANNOTCUT_EXPORT_TIMES").is_some())
}

/// Does `what`, and adds how long it took to `work`.
pub fn timed<T>(work: Work, what: impl FnOnce() -> T) -> T {
    if !kept() {
        return what();
    }
    let began = Instant::now();
    let made = what();
    SPENT[work as usize].fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
    TIMES[work as usize].fetch_add(1, Ordering::Relaxed);
    made
}

/// A line for each kind of work done over `frames` frames since the last report.
pub fn report(frames: i64) -> String {
    let mut lines = String::new();
    for (name, (spent, times)) in NAMES.iter().zip(SPENT.iter().zip(&TIMES)) {
        let (spent, times) = (spent.swap(0, Ordering::Relaxed), times.swap(0, Ordering::Relaxed));
        if times > 0 {
            let milliseconds = spent as f64 / 1000.0;
            let each = milliseconds / frames.max(1) as f64;
            lines += &format!("{name:<34} {:>8.1} s {each:>8.2} ms a frame {times:>8} times\n", milliseconds / 1000.0);
        }
    }
    lines
}
