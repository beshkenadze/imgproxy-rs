use tokio::sync::watch;

/// A gate that opens once and stays open. Only the filling task waits for it,
/// so there is no blocking wait.
pub(crate) struct Latch {
    released: watch::Sender<bool>,
}

impl Latch {
    pub(crate) fn new() -> Self {
        Self {
            released: watch::Sender::new(false),
        }
    }

    pub(crate) fn release(&self) {
        self.released.send_replace(true);
    }

    pub(crate) async fn wait(&self) {
        // The sender lives in `self`, so the channel cannot close here.
        let _ = self
            .released
            .subscribe()
            .wait_for(|released| *released)
            .await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::time::timeout;

    use super::*;

    const SHORT: Duration = Duration::from_millis(20);
    const LONG: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn new_latch_is_not_released() {
        let latch = Latch::new();

        assert!(timeout(SHORT, latch.wait()).await.is_err());
    }

    #[tokio::test]
    async fn latch_release() {
        let latch = Latch::new();
        latch.release();

        timeout(LONG, latch.wait()).await.unwrap();
    }

    #[tokio::test]
    async fn latch_multiple_waiters() {
        let latch = Arc::new(Latch::new());
        let waiters: Vec<_> = (0..10)
            .map(|_| {
                let latch = latch.clone();
                tokio::spawn(async move { latch.wait().await })
            })
            .collect();

        tokio::time::sleep(SHORT).await;
        assert!(waiters.iter().all(|w| !w.is_finished()));

        latch.release();

        for waiter in waiters {
            timeout(LONG, waiter).await.unwrap().unwrap();
        }
    }

    #[tokio::test]
    async fn latch_multiple_releases() {
        let latch = Latch::new();
        latch.release();
        latch.release();
        latch.release();

        timeout(LONG, latch.wait()).await.unwrap();
    }
}
