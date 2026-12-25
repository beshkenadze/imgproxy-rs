use std::sync::{Condvar, Mutex};

use tokio::sync::Notify;

#[derive(Default)]
struct State {
    cursor: u64,
    closed: bool,
}

/// Signals an event to any number of blocking and async waiters.
///
/// A waiter takes the [`cursor`](Cond::cursor), checks its condition and then
/// passes the cursor to a wait: a tick between the check and the wait makes
/// the wait return at once, so no tick is lost.
#[derive(Default)]
pub(crate) struct Cond {
    state: Mutex<State>,
    blocking: Condvar,
    notify: Notify,
}

impl Cond {
    pub(crate) fn cursor(&self) -> u64 {
        self.state.lock().unwrap().cursor
    }

    /// Wakes all waiters. Does nothing after [`close`](Cond::close).
    pub(crate) fn tick(&self) {
        self.update(|state| {
            if !state.closed {
                state.cursor += 1;
            }
        });
    }

    /// Wakes all waiters and makes every later wait return at once.
    pub(crate) fn close(&self) {
        self.update(|state| state.closed = true);
    }

    fn update(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().unwrap());
        self.blocking.notify_all();
        self.notify.notify_waiters();
    }

    /// Blocks until a tick after `cursor` and returns the new cursor.
    pub(crate) fn wait(&self, cursor: u64) -> u64 {
        let state = self.state.lock().unwrap();
        self.blocking
            .wait_while(state, |state| state.cursor == cursor && !state.closed)
            .unwrap()
            .cursor
    }

    /// The async form of [`wait`](Cond::wait).
    pub(crate) async fn wait_async(&self, cursor: u64) -> u64 {
        // `Notified` sees every `notify_waiters` call made after its creation,
        // so it must exist before the state check.
        let notified = self.notify.notified();
        {
            let state = self.state.lock().unwrap();
            if state.cursor != cursor || state.closed {
                return state.cursor;
            }
        }
        notified.await;
        self.cursor()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};
    use std::thread;
    use std::time::Duration;

    use super::*;
    use crate::tests::{within, within_async};

    #[test]
    fn basic_wait_and_tick() {
        let cond = Arc::new(Cond::default());
        let cursor = cond.cursor();

        let ticker = cond.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            ticker.tick();
        });

        assert_eq!(within(move || cond.wait(cursor)), cursor + 1);
    }

    #[test]
    fn basic_wait_and_tick_async() {
        let cond = Arc::new(Cond::default());
        let cursor = cond.cursor();

        let ticker = cond.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            ticker.tick();
        });

        assert_eq!(within_async(cond.wait_async(cursor)), cursor + 1);
    }

    #[test]
    fn tick_before_wait_is_not_lost() {
        let cond = Arc::new(Cond::default());
        let cursor = cond.cursor();
        cond.tick();

        assert_eq!(within_async(cond.wait_async(cursor)), cursor + 1);
        assert_eq!(within(move || cond.wait(cursor)), cursor + 1);
    }

    #[test]
    fn wait_multiple_waiters() {
        let cond = Arc::new(Cond::default());
        let cursor = cond.cursor();

        let started = Arc::new(Barrier::new(11));

        let waiters: Vec<_> = (0..10)
            .map(|_| {
                let cond = cond.clone();
                let started = started.clone();
                thread::spawn(move || {
                    started.wait();
                    cond.wait(cursor)
                })
            })
            .collect();

        started.wait();
        // Give the threads time to block, so that they need the wake-up.
        thread::sleep(Duration::from_millis(50));
        assert!(waiters.iter().all(|waiter| !waiter.is_finished()));

        cond.tick();

        within(move || {
            for waiter in waiters {
                assert_eq!(waiter.join().unwrap(), cursor + 1);
            }
        });
    }

    #[test]
    fn close() {
        let cond = Arc::new(Cond::default());
        let cursor = cond.cursor();
        cond.close();
        cond.close();
        cond.tick();

        assert_eq!(within_async(cond.wait_async(cursor)), cursor);
        assert_eq!(within(move || cond.wait(cursor)), cursor);
    }

    #[test]
    fn rapid_ticks_and_waits() {
        const ITERATIONS: usize = 1000;

        let cond = Arc::new(Cond::default());

        let ticker = cond.clone();
        let mut threads = vec![thread::spawn(move || {
            for _ in 0..ITERATIONS {
                thread::sleep(Duration::from_micros(1));
                ticker.tick();
            }
            ticker.close();
        })];

        for _ in 0..10 {
            let cond = cond.clone();
            threads.push(thread::spawn(move || {
                let mut cursor = cond.cursor();
                for _ in 0..ITERATIONS / 10 {
                    cursor = cond.wait(cursor);
                }
            }));
        }

        within(move || {
            for thread in threads {
                thread.join().unwrap();
            }
        });
    }
}
