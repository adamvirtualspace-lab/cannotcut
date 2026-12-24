//! Work on a picture's rows, shared between threads: each gets a band of whole rows, so what
//! comes out is the same as from one thread. The threads are kept, and shared by all who have
//! work for them, so that a film's stages working at once do not swamp the computer; and they
//! give way to other programs.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;

/// How many threads a frame is drawn on: some are left for the encoder and the computer's user.
pub fn threads() -> usize {
    static THREADS: OnceLock<usize> = OnceLock::new();
    *THREADS.get_or_init(|| {
        let asked = std::env::var("CANNOTCUT_EXPORT_THREADS").ok().and_then(|text| text.parse().ok());
        asked.unwrap_or_else(|| thread::available_parallelism().map_or(1, |count| count.get() * 2 / 3)).max(1)
    })
}

/// Calls `work` with bands of `data`, whose rows are `row` long, and each band's first row.
pub fn spread<T: Send>(data: &mut [T], row: usize, work: impl Fn(usize, &mut [T]) + Sync) {
    if row == 0 || data.is_empty() {
        return;
    }
    let rows = data.len().div_ceil(row);
    // Twice as many bands as threads: some bands have more to do than others.
    let band = rows.div_ceil(threads() * 2).max(1);
    if threads() == 1 || rows <= band {
        return work(0, data);
    }
    let bands = Mutex::new(data.chunks_mut(band * row).enumerate());
    share(&|| {
        loop {
            let next = bands.lock().expect("no band is held while working").next();
            let Some((index, part)) = next else { break };
            work(index * band, part);
        }
    });
}

/// Something to be done by several threads at once.
struct Shared {
    /// What each does. Only called between `share` starting and it returning.
    work: *const (dyn Fn() + Sync),
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// How many threads are at it.
    at_work: usize,
    /// No more are to start.
    closed: bool,
    failed: bool,
}

// `work` is `Sync`, and see `share` for how long it lasts.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

struct Workers {
    waiting: Mutex<VecDeque<Arc<Shared>>>,
    called: Condvar,
}

fn workers() -> &'static Workers {
    static WORKERS: OnceLock<&'static Workers> = OnceLock::new();
    WORKERS.get_or_init(|| {
        let workers: &'static Workers =
            Box::leak(Box::new(Workers { waiting: Mutex::default(), called: Condvar::new() }));
        for _ in 0..threads() {
            let _ = thread::Builder::new().name("cannotcut-rows".to_string()).spawn(|| {
                give_way();
                loop {
                    let mut waiting = workers.waiting.lock().expect("nothing fails holding it");
                    let shared = loop {
                        match waiting.pop_front() {
                            Some(shared) => break shared,
                            None => waiting = workers.called.wait(waiting).expect("nor here"),
                        }
                    };
                    drop(waiting);
                    shared.join();
                }
            });
        }
        workers
    })
}

impl Shared {
    /// Lends a hand, unless it is done already.
    fn join(&self) {
        {
            let mut state = self.state.lock().expect("nothing fails holding it");
            if state.closed {
                return;
            }
            state.at_work += 1;
        }
        // SAFETY: not closed yet, and now counted: `share` waits for this to end.
        let done = catch_unwind(AssertUnwindSafe(|| unsafe { (*self.work)() }));
        let mut state = self.state.lock().expect("nothing fails holding it");
        state.at_work -= 1;
        state.failed |= done.is_err();
        self.changed.notify_all();
    }
}

/// Calls `work` on this thread, and on as many others at once as are free, until all are done.
fn share(work: &(dyn Fn() + Sync)) {
    // SAFETY: only the lifetime is changed; no thread calls it once this has returned.
    let work = unsafe { std::mem::transmute::<&(dyn Fn() + Sync), &'static (dyn Fn() + Sync)>(work) };
    let shared = Arc::new(Shared { work, state: Mutex::default(), changed: Condvar::new() });
    let workers = workers();
    let others = threads() - 1;
    workers
        .waiting
        .lock()
        .expect("nothing fails holding it")
        .extend(std::iter::repeat_n(shared.clone(), others));
    workers.called.notify_all();
    shared.join();
    let mut state = shared.state.lock().expect("nothing fails holding it");
    state.closed = true;
    while state.at_work > 0 {
        state = shared.changed.wait(state).expect("nothing fails holding it");
    }
    let failed = state.failed;
    drop(state);
    assert!(!failed, "work on a picture failed");
}

/// Has the thread run only when others with more to do on the computer do not.
pub fn give_way() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentThread() -> isize;
            fn SetThreadPriority(thread: isize, priority: i32) -> i32;
        }
        const BELOW_NORMAL: i32 = -1;
        // SAFETY: a thread's own handle, always there.
        unsafe { SetThreadPriority(GetCurrentThread(), BELOW_NORMAL) };
    }
}

#[cfg(test)]
mod tests {
    use super::spread;

    #[test]
    fn every_row_is_worked_on_once_and_knows_its_place() {
        // Rows of 7, the last one short, and fewer rows than bands.
        for length in [7 * 1000 + 3, 7 * 2, 5, 0] {
            let mut data = vec![0usize; length];
            spread(&mut data, 7, |first, rows| {
                for (at, value) in rows.iter_mut().enumerate() {
                    *value += first * 7 + at + 1;
                }
            });
            assert!(data.iter().enumerate().all(|(at, value)| *value == at + 1), "{length}");
        }
    }

    #[test]
    fn many_at_once_each_get_all_their_rows_done() {
        std::thread::scope(|scope| {
            for seed in 0..6usize {
                scope.spawn(move || {
                    for round in 0..300 {
                        let mut data = vec![0usize; 640];
                        spread(&mut data, 10, |first, rows| {
                            rows.iter_mut().enumerate().for_each(|(at, value)| *value = first * 10 + at + seed + round);
                        });
                        assert!(data.iter().enumerate().all(|(at, value)| *value == at + seed + round));
                    }
                });
            }
        });
    }

    #[test]
    fn a_failure_is_told_to_the_one_whose_work_it_was() {
        let failed = std::panic::catch_unwind(|| {
            spread(&mut vec![0; 1000], 1, |first, _| assert!(first < 500, "on purpose"));
        });
        assert!(failed.is_err());
        // And the threads go on.
        let mut data = vec![0; 1000];
        spread(&mut data, 1, |_, rows| rows.fill(1));
        assert!(data.iter().all(|value| *value == 1));
    }
}
