use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use crate::Format;

#[derive(Clone, Default)]
pub(crate) struct SharedBuf(Arc<Mutex<Vec<u8>>>);

impl SharedBuf {
    pub fn take(&self) -> String {
        String::from_utf8(std::mem::take(&mut self.0.lock().unwrap())).unwrap()
    }
}

impl Write for SharedBuf {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Cuts the timestamp from the start of a record.
pub(crate) fn strip_time(format: Format, record: &str) -> String {
    let len = match format {
        Format::Pretty => "2006-01-02 15:04:05 ".len(),
        Format::Structured => "time=\"2006-01-02 15:04:05\" ".len(),
        Format::Json | Format::Gcp => record.find(',').unwrap() + 1,
    };
    record[len..].to_owned()
}
