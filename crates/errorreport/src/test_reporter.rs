use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use http::Request;
use imgproxy_base::errctx::Error;
use imgproxy_meta::Value;

use crate::Backend;

/// One captured call to [`crate::Reporter::report`].
#[derive(Clone)]
pub struct TestReport {
    pub err: Error,
    pub req: Option<Arc<Request<()>>>,
    pub meta: HashMap<String, Value>,
}

/// Captures what a reporter made with [`crate::Reporter::new_test`] reports.
/// Clones share the captured reports.
#[derive(Clone, Default)]
pub struct TestReporter {
    reports: Arc<Mutex<Vec<TestReport>>>,
}

impl TestReporter {
    fn lock(&self) -> MutexGuard<'_, Vec<TestReport>> {
        self.reports.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn reports(&self) -> Vec<TestReport> {
        self.lock().clone()
    }

    pub fn called(&self) -> bool {
        !self.lock().is_empty()
    }
}

impl Backend for TestReporter {
    fn report(&self, err: &Error, req: Option<&Arc<Request<()>>>, meta: &HashMap<String, Value>) {
        self.lock().push(TestReport {
            err: err.clone(),
            req: req.cloned(),
            meta: meta.clone(),
        });
    }

    fn close(&self) {}
}
