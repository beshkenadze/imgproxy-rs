use std::fmt;
use std::future::Future;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc as std_mpsc;
use std::thread;
use std::time::Duration;

use tokio::runtime::Builder;
use tokio::sync::mpsc;
use tokio::task::JoinSet;

enum Message<J> {
    Job(J, Slot),
    Flush(std_mpsc::Sender<()>),
}

/// The place of a job in the queue, free again when the job is done.
struct Slot(Arc<AtomicUsize>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// How many jobs a [`Delivery`] takes before it drops new ones.
#[derive(Clone, Copy, Debug)]
pub enum Capacity {
    /// Jobs that wait. A job stops waiting when the thread takes it out of the
    /// queue, like a value in a Go channel.
    Waiting(usize),
    /// Jobs that wait or run.
    Unfinished(usize),
}

/// The job was dropped because too many are waiting.
#[derive(Debug)]
pub struct QueueFull;

impl fmt::Display for QueueFull {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the queue is full; this report will be dropped")
    }
}

impl std::error::Error for QueueFull {}

/// A thread with its own runtime that handles jobs, so that reporting an error
/// never blocks a request.
///
/// The thread ends when the `Delivery` is dropped and the queued jobs are done.
pub struct Delivery<J> {
    queue: mpsc::UnboundedSender<Message<J>>,
    pending: Arc<AtomicUsize>,
    capacity: usize,
}

impl<J: Send + 'static> Delivery<J> {
    /// `init` runs on the new thread, inside its runtime, and returns the
    /// handler. Tasks that it spawns live as long as the thread.
    ///
    /// `concurrency` limits the jobs that run at the same time.
    pub fn start<I, H, F>(
        name: &str,
        capacity: Capacity,
        concurrency: usize,
        init: I,
    ) -> io::Result<Self>
    where
        I: FnOnce() -> H + Send + 'static,
        H: Fn(J) -> F + Send + Sync + 'static,
        F: Future<Output = ()> + Send + 'static,
    {
        let runtime = Builder::new_current_thread().enable_all().build()?;
        let (queue, jobs) = mpsc::unbounded_channel();
        let (capacity, frees_early) = match capacity {
            Capacity::Waiting(n) => (n, true),
            Capacity::Unfinished(n) => (n, false),
        };

        thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                runtime.block_on(async move { run(jobs, concurrency, frees_early, init()).await })
            })?;

        Ok(Self {
            queue,
            pending: Arc::default(),
            capacity,
        })
    }

    pub fn push(&self, job: J) -> Result<(), QueueFull> {
        let slot = Slot(Arc::clone(&self.pending));
        if self.pending.fetch_add(1, Ordering::AcqRel) >= self.capacity {
            return Err(QueueFull);
        }

        self.queue
            .send(Message::Job(job, slot))
            .map_err(|_| QueueFull)
    }

    /// Blocks until the jobs pushed so far are done, `None` without a limit.
    /// Returns whether they are.
    pub fn flush(&self, timeout: Option<Duration>) -> bool {
        let (done, wait) = std_mpsc::channel();
        if self.queue.send(Message::Flush(done)).is_err() {
            return false;
        }

        match timeout {
            Some(timeout) => wait.recv_timeout(timeout).is_ok(),
            None => wait.recv().is_ok(),
        }
    }
}

async fn run<J, H, F>(
    mut jobs: mpsc::UnboundedReceiver<Message<J>>,
    concurrency: usize,
    frees_early: bool,
    handler: H,
) where
    J: Send + 'static,
    H: Fn(J) -> F + Send + Sync + 'static,
    F: Future<Output = ()> + Send + 'static,
{
    let handler = Arc::new(handler);
    let mut running = JoinSet::new();

    loop {
        // A job stays in the queue until it can run.
        while running.try_join_next().is_some() {}
        while running.len() >= concurrency {
            running.join_next().await;
        }

        match jobs.recv().await {
            Some(Message::Job(job, slot)) => {
                let slot = (!frees_early).then_some(slot);
                // A panic of the handler stays in its task.
                let handler = Arc::clone(&handler);
                running.spawn(async move {
                    let _slot = slot;
                    handler(job).await;
                });
            }
            Some(Message::Flush(done)) => {
                while running.join_next().await.is_some() {}
                let _ = done.send(());
            }
            None => break,
        }
    }

    while running.join_next().await.is_some() {}
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Instant;

    use super::*;

    #[test]
    fn flush_waits_for_the_jobs() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let delivery = Delivery::start("test", Capacity::Unfinished(10), 1, move || {
            move |n: u32| {
                let sink = Arc::clone(&sink);
                async move {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    sink.lock().unwrap().push(n);
                }
            }
        })
        .unwrap();

        for n in 0..5 {
            delivery.push(n).unwrap();
        }

        assert!(delivery.flush(None));
        assert_eq!(*seen.lock().unwrap(), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn a_full_queue_drops_jobs_and_flush_times_out() {
        let delivery = Delivery::start("test", Capacity::Unfinished(2), 2, || {
            |()| async { std::future::pending::<()>().await }
        })
        .unwrap();

        delivery.push(()).unwrap();
        delivery.push(()).unwrap();
        assert!(delivery.push(()).is_err());
        // A rejected job must not take a place.
        assert_eq!(delivery.pending.load(Ordering::Acquire), 2);

        let start = Instant::now();
        assert!(!delivery.flush(Some(Duration::from_millis(50))));
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_panic_in_a_job_frees_its_place() {
        let delivery = Delivery::start("test", Capacity::Unfinished(1), 1, || {
            |fail: bool| {
                assert!(!fail, "job failed");
                async {}
            }
        })
        .unwrap();

        delivery.push(true).unwrap();
        assert!(delivery.flush(Some(Duration::from_secs(5))));
        delivery.push(false).unwrap();
        assert!(delivery.flush(Some(Duration::from_secs(5))));
    }

    /// Go `chan` of 3 with one worker: 3 while the worker did not start, and one
    /// more when it took the first out.
    #[test]
    fn only_waiting_jobs_count_like_in_a_channel() {
        let (start, wait_start) = std_mpsc::channel::<()>();
        let (taken, wait_taken) = std_mpsc::channel();
        let (finish, wait_finish) = tokio::sync::watch::channel(false);

        let delivery = Delivery::start("test", Capacity::Waiting(3), 1, move || {
            let _ = wait_start.recv();
            move |n: u32| {
                let _ = taken.send(n);
                let mut finish = wait_finish.clone();
                async move {
                    let _ = finish.wait_for(|done| *done).await;
                }
            }
        })
        .unwrap();

        for n in 0..3 {
            delivery.push(n).unwrap();
        }
        assert!(delivery.push(3).is_err(), "the worker is idle");

        start.send(()).unwrap();
        assert_eq!(wait_taken.recv_timeout(Duration::from_secs(10)), Ok(0));
        delivery.push(4).unwrap();
        assert!(delivery.push(5).is_err(), "one job is active");

        finish.send(true).unwrap();
        assert!(delivery.flush(Some(Duration::from_secs(10))));
        assert_eq!(wait_taken.try_iter().collect::<Vec<_>>(), [1, 2, 4]);
    }
}
