//! The msgpack body of a request to the `/v0.4/traces` endpoint.

use crate::span::SpanData;

/// A batch of trace chunks.
#[derive(Default)]
pub(crate) struct Payload {
    pub(crate) traces: usize,
    buf: Vec<u8>,
}

impl Payload {
    pub(crate) fn push(&mut self, spans: &[Option<SpanData>]) {
        self.traces += 1;
        array(&mut self.buf, spans.len());
        for span in spans.iter().flatten() {
            write_span(&mut self.buf, span);
        }
    }

    pub(crate) fn size(&self) -> usize {
        self.buf.len()
    }

    pub(crate) fn into_body(self) -> Vec<u8> {
        let mut body = Vec::with_capacity(self.buf.len() + 5);
        array(&mut body, self.traces);
        body.extend_from_slice(&self.buf);
        body
    }
}

fn write_span(buf: &mut Vec<u8>, span: &SpanData) {
    buf.push(0x80 | 13);

    for (key, value) in [
        ("name", &*span.name),
        ("service", &span.service),
        ("resource", &span.resource),
        ("type", &span.span_type),
    ] {
        string(buf, key);
        string(buf, value);
    }

    string(buf, "start");
    int(buf, span.start);
    string(buf, "duration");
    int(buf, span.duration);

    string(buf, "meta");
    map(buf, span.meta.len());
    for (key, value) in &span.meta {
        string(buf, key);
        string(buf, value);
    }
    string(buf, "meta_struct");
    map(buf, 0);
    string(buf, "metrics");
    map(buf, span.metrics.len());
    for (key, value) in &span.metrics {
        string(buf, key);
        buf.push(0xcb);
        buf.extend_from_slice(&value.to_be_bytes());
    }

    for (key, value) in [
        ("span_id", span.span_id),
        ("trace_id", span.trace_id),
        ("parent_id", span.parent_id),
        ("error", u64::from(span.error)),
    ] {
        string(buf, key);
        uint(buf, value);
    }
}

fn array(buf: &mut Vec<u8>, len: usize) {
    header(buf, len, (0x90, 16), None, 0xdc);
}

fn map(buf: &mut Vec<u8>, len: usize) {
    header(buf, len, (0x80, 16), None, 0xde);
}

fn string(buf: &mut Vec<u8>, s: &str) {
    header(buf, s.len(), (0xa0, 32), Some(0xd9), 0xda);
    buf.extend_from_slice(s.as_bytes());
}

/// `fixed` is the marker and the limit of the one-byte form. The marker of the
/// 32-bit length follows the one of the 16-bit length.
fn header(buf: &mut Vec<u8>, len: usize, fixed: (u8, usize), len8: Option<u8>, len16: u8) {
    if len < fixed.1 {
        buf.push(fixed.0 | len as u8);
    } else if let (Some(marker), Ok(len)) = (len8, u8::try_from(len)) {
        buf.extend_from_slice(&[marker, len]);
    } else if let Ok(len) = u16::try_from(len) {
        buf.push(len16);
        buf.extend_from_slice(&len.to_be_bytes());
    } else {
        buf.push(len16 + 1);
        buf.extend_from_slice(&(len as u32).to_be_bytes());
    }
}

fn int(buf: &mut Vec<u8>, value: i64) {
    match u64::try_from(value) {
        Ok(value) => uint(buf, value),
        Err(_) => {
            buf.push(0xd3);
            buf.extend_from_slice(&value.to_be_bytes());
        }
    }
}

fn uint(buf: &mut Vec<u8>, value: u64) {
    if value < 0x80 {
        buf.push(value as u8);
    } else if let Ok(value) = u32::try_from(value) {
        buf.push(0xce);
        buf.extend_from_slice(&value.to_be_bytes());
    } else {
        buf.push(0xcf);
        buf.extend_from_slice(&value.to_be_bytes());
    }
}
