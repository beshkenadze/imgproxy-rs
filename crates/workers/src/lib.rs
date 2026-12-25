//! Port of the Go `workers` package: limits the number of concurrent image
//! processings and, optionally, the number of requests that wait for one.

mod config;
mod errors;

use std::sync::Arc;

use imgproxy_base::errctx::Result;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub use config::*;
pub use errors::TooManyRequestsError;

#[derive(Debug)]
pub struct Workers {
    /// Counts the running and the waiting requests; `None` if the queue is
    /// not limited.
    queue: Option<Arc<Semaphore>>,
    workers: Arc<Semaphore>,
}

/// An acquired worker. Dropping it is the Go release function.
#[derive(Debug)]
#[must_use = "the worker is released when the guard is dropped"]
pub struct WorkerGuard {
    // Fields drop in this order: the worker first, then its place in the queue.
    _worker: OwnedSemaphorePermit,
    _queue: Option<OwnedSemaphorePermit>,
}

impl Workers {
    pub fn new(config: &Config) -> Result<Self> {
        config.validate()?;

        let queue = (config.requests_queue_size > 0).then(|| {
            semaphore(
                config
                    .requests_queue_size
                    .saturating_add(config.workers_number),
            )
        });

        Ok(Self {
            queue,
            workers: semaphore(config.workers_number),
        })
    }

    /// Waits for a free worker. Fails with [`TooManyRequestsError`] at once if
    /// the queue is full.
    ///
    /// The Go context is the future itself: when the request is cancelled or
    /// times out, drop the future, and its place in the queue is free again.
    pub async fn acquire(&self) -> Result<WorkerGuard> {
        let queue = match &self.queue {
            Some(queue) => Some(
                Arc::clone(queue)
                    .try_acquire_owned()
                    .map_err(|_| errors::new_too_many_requests_error())?,
            ),
            None => None,
        };

        let worker = Arc::clone(&self.workers)
            .acquire_owned()
            .await
            .expect("the semaphore is never closed");

        Ok(WorkerGuard {
            _worker: worker,
            _queue: queue,
        })
    }
}

fn semaphore(permits: i64) -> Arc<Semaphore> {
    let permits = usize::try_from(permits).unwrap_or(usize::MAX);
    Arc::new(Semaphore::new(permits.min(Semaphore::MAX_PERMITS)))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use imgproxy_base::errctx::Error;
    use tokio::task::JoinSet;
    use tokio::time::{sleep, timeout};

    use super::*;

    fn workers(requests_queue_size: i64, workers_number: i64) -> Arc<Workers> {
        Arc::new(
            Workers::new(&Config {
                requests_queue_size,
                workers_number,
            })
            .unwrap(),
        )
    }

    /// `n` concurrent requests; returns the number of acquired workers and
    /// the errors of the others.
    async fn acquire(workers: &Arc<Workers>, n: usize, delay: Duration) -> (usize, Vec<Error>) {
        let mut tasks = JoinSet::new();
        for _ in 0..n {
            let workers = Arc::clone(workers);
            tasks.spawn(async move {
                let _guard = workers.acquire().await?;
                sleep(delay).await;
                Ok(())
            });
        }

        let results = tasks.join_all().await;
        let errors: Vec<Error> = results.into_iter().filter_map(Result::err).collect();
        (n - errors.len(), errors)
    }

    #[tokio::test]
    async fn queue_disabled() {
        let (acquired, errors) = acquire(&workers(0, 2), 4, Duration::from_millis(10)).await;
        assert_eq!(acquired, 4);
        assert!(errors.is_empty());
    }

    #[tokio::test]
    async fn queue_enabled() {
        let workers = workers(1, 2);

        let (acquired, errors) = acquire(&workers, 3, Duration::from_millis(10)).await;
        assert_eq!(acquired, 3);
        assert!(errors.is_empty());

        let (acquired, errors) = acquire(&workers, 6, Duration::from_millis(10)).await;
        assert_eq!(acquired, 3);
        for err in errors {
            assert!(err.is::<TooManyRequestsError>());
            assert_eq!(err.to_string(), "Too many requests");
            assert_eq!(err.status_code(), 429);
            assert_eq!(err.public_message(), "Too many requests");
            assert!(!err.should_report());
        }
    }

    /// Go `TestContextTimeout`; Go `TestContextCanceled` has no counterpart,
    /// because a cancelled request does not poll the future.
    #[tokio::test]
    async fn context_timeout() {
        let workers = workers(1, 1);
        let guard = workers.acquire().await.unwrap();

        // More waiters than the queue can hold: each one has to free its place.
        for _ in 0..3 {
            timeout(Duration::from_millis(5), workers.acquire())
                .await
                .expect_err("the worker is busy");
        }

        drop(guard);
        let (acquired, _) = acquire(&workers, 2, Duration::from_millis(1)).await;
        assert_eq!(acquired, 2);
    }

    #[test]
    fn semaphores_invalid_config() {
        for (requests_queue_size, workers_number) in [(0, 0), (-1, 1)] {
            assert!(
                Workers::new(&Config {
                    requests_queue_size,
                    workers_number,
                })
                .is_err()
            );
        }
    }

    #[test]
    fn huge_config_does_not_panic() {
        workers(i64::MAX, i64::MAX);
    }
}
