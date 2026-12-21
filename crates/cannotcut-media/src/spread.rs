//! Work on a picture's rows, shared between threads: each gets a band of whole rows, so what
//! comes out is the same as from one thread.

use std::sync::OnceLock;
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
    let bands = std::sync::Mutex::new(data.chunks_mut(band * row).enumerate());
    thread::scope(|scope| {
        for _ in 0..threads() {
            scope.spawn(|| {
                loop {
                    let next = bands.lock().expect("no band is held while working").next();
                    let Some((index, part)) = next else { break };
                    work(index * band, part);
                }
            });
        }
    });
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
}
