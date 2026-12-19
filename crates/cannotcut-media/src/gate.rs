//! Keeps scrubbing fast across many clips from piling up decoders. A scrubber that is dropped
//! lets its thread finish alone, and opening a file or closing a decoder takes far longer than
//! the pointer takes to pass a clip: without a limit, hundreds of threads end up holding
//! gigabytes for clips no longer looked at.

use std::sync::{Condvar, Mutex, MutexGuard};

/// Counts the files being opened and the decoders being closed down, and holds back the next
/// file while there are too many. Files open and in use do not count.
pub(crate) struct Gate {
    busy: Mutex<usize>,
    changed: Condvar,
    most: usize,
}

/// One of the places in a [`Gate`], given back when dropped.
pub(crate) struct Pass<'a>(&'a Gate);

impl Gate {
    pub(crate) const fn new(most: usize) -> Self {
        Self {
            busy: Mutex::new(0),
            changed: Condvar::new(),
            most,
        }
    }

    /// Waits for a place. None once `given_up` says it is no longer wanted; whoever makes that
    /// true has to call [`recheck`](Self::recheck) after.
    pub(crate) fn enter(&self, given_up: impl Fn() -> bool) -> Option<Pass<'_>> {
        let mut busy = self.lock();
        loop {
            if given_up() {
                return None;
            }
            if *busy < self.most {
                *busy += 1;
                return Some(Pass(self));
            }
            busy = self.changed.wait(busy).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    /// Takes a place without waiting, even past the limit: for closing down, which must not be
    /// held up but is to hold up what comes next.
    pub(crate) fn push_in(&self) -> Pass<'_> {
        *self.lock() += 1;
        Pass(self)
    }

    /// Has everyone waiting look again at whether they are still wanted.
    pub(crate) fn recheck(&self) {
        // Holding the lock means nobody is between looking and starting to wait.
        let _busy = self.lock();
        self.changed.notify_all();
    }

    fn lock(&self) -> MutexGuard<'_, usize> {
        self.busy.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        *self.0.lock() -= 1;
        self.0.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    #[test]
    fn a_full_gate_waits_for_a_place() {
        let gate = Gate::new(1);
        let held = gate.enter(|| false).expect("a place is free");
        thread::scope(|scope| {
            let (entered, got_in) = mpsc::channel();
            let gate = &gate;
            scope.spawn(move || {
                let pass = gate.enter(|| false);
                entered.send(pass.is_some()).unwrap();
            });
            assert!(got_in.try_recv().is_err());
            drop(held);
            assert!(got_in.recv().unwrap());
        });
        assert_eq!(*gate.lock(), 0);
    }

    #[test]
    fn giving_up_ends_the_wait() {
        let gate = Gate::new(1);
        let _held = gate.enter(|| false);
        let given_up = AtomicBool::new(false);
        thread::scope(|scope| {
            let waiting = scope.spawn(|| gate.enter(|| given_up.load(Ordering::SeqCst)).is_none());
            given_up.store(true, Ordering::SeqCst);
            gate.recheck();
            assert!(waiting.join().unwrap());
        });
    }

    #[test]
    fn closing_down_never_waits_but_holds_up_the_next() {
        let gate = Gate::new(1);
        let closing = [gate.push_in(), gate.push_in()];
        assert_eq!(*gate.lock(), 2);
        drop(closing);
        assert!(gate.enter(|| false).is_some());
    }
}
