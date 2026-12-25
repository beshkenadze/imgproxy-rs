use std::fs::{File, Metadata};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http::header::{
    ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, HeaderMap, HeaderValue,
    LAST_MODIFIED, RANGE,
};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_httpheaders::SNIFF_LEN;
use imgproxy_storage::common::is_not_modified;
use imgproxy_storage::{Context, ObjectReader, Reader};
use jiff::ZonedDateTime;
use jiff::tz::TimeZone;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, BufReader};

use crate::{Storage, mime};

/// Each read of a `tokio::fs::File` is a round trip to the blocking pool, and
/// the body is read 4 KiB at a time (`imgproxy_asyncbuffer::CHUNK_SIZE`). Go
/// reads the file with plain `read` calls and needs no buffer.
const MAX_READ_BUFFER_SIZE: i64 = 256 * 1024;

fn buffered<R: AsyncRead>(r: R, size: i64) -> BufReader<R> {
    BufReader::with_capacity(size.clamp(4096, MAX_READ_BUFFER_SIZE) as usize, r)
}

#[async_trait]
impl Reader for Storage {
    async fn get_object(
        &self,
        _ctx: &Context,
        req_header: &HeaderMap,
        _bucket: &str,
        name: &str,
        _query: &str,
    ) -> Result<ObjectReader> {
        if name.is_empty() {
            return Ok(ObjectReader::not_found(
                "invalid FS Storage URL: object name is empty",
            ));
        }

        let name = format!("/{name}");
        let path = self.full_path(&name);

        // Open, stat, sniff and seek in one trip to the blocking pool.
        let req_header = req_header.clone();
        tokio::task::spawn_blocking(move || open_object(&path, &name, &req_header)).await?
    }
}

fn open_object(path: &Path, name: &str, req_header: &HeaderMap) -> Result<ObjectReader> {
    let mut f = match File::open(path) {
        Ok(f) => f,
        Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(ObjectReader::not_found(format!("{name} doesn't exist")));
        }
        Err(err) => {
            return Err(Error::new(err).with_prefix(format!("open {}", path.display())));
        }
    };

    let fi = f.metadata()?;
    if fi.is_dir() {
        return Ok(ObjectReader::not_found(format!("{name} is directory")));
    }

    let mut header = HeaderMap::new();
    header.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));

    let content_type = detect_content_type(&mut f, path)?;
    if let Ok(value) = HeaderValue::from_str(&content_type)
        && !value.is_empty()
    {
        header.insert(CONTENT_TYPE, value);
    }

    let file_size = fi.len() as i64;
    let range = req_header.get(RANGE).map_or(Ok(""), HeaderValue::to_str);
    let Ok((start, end)) = range
        .map_err(drop)
        .and_then(|range| imgproxy_httprange::parse(range).map_err(drop))
    else {
        return Ok(ObjectReader::invalid_range());
    };

    // As in Go, `bytes=0-0` gives the full object.
    if end != 0 {
        let end = if end < 0 { file_size - 1 } else { end };
        // `end` can be the largest `i64`; Go wraps around too.
        let size = end.wrapping_sub(start).wrapping_add(1);

        f.seek(SeekFrom::Start(start.max(0) as u64))?;

        header.insert(CONTENT_LENGTH, HeaderValue::from(size));
        header.insert(
            CONTENT_RANGE,
            header_value(format!("bytes {start}-{end}/{file_size}")),
        );

        let body = buffered(tokio::fs::File::from_std(f).take(size.max(0) as u64), size);
        return Ok(ObjectReader::partial_content(header, Box::new(body)));
    }

    header.insert(ETAG, header_value(build_etag(name, &fi)?));
    header.insert(
        LAST_MODIFIED,
        header_value(format_mod_time(fi.modified()?, TimeZone::system())),
    );
    header.insert(CONTENT_LENGTH, HeaderValue::from(file_size));

    if is_not_modified(req_header, &header) {
        return Ok(ObjectReader::not_modified(&header));
    }

    Ok(ObjectReader::ok(
        header,
        Box::new(buffered(tokio::fs::File::from_std(f), file_size)),
    ))
}

fn header_value(value: String) -> HeaderValue {
    HeaderValue::try_from(value).expect("the value is ASCII")
}

fn build_etag(path: &str, fi: &Metadata) -> io::Result<String> {
    let tag = format!("{path}__{}__{}", fi.len(), unix_nanos(fi.modified()?));
    let hash = Sha256::digest(tag.as_bytes());

    Ok(format!("\"{}\"", URL_SAFE_NO_PAD.encode(hash)))
}

fn unix_nanos(t: SystemTime) -> i128 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(err) => -(err.duration().as_nanos() as i128),
    }
}

/// Detects the content type by the content, then by the extension. Leaves the
/// file at its beginning.
fn detect_content_type(f: &mut File, path: &Path) -> io::Result<String> {
    let mut head = Vec::with_capacity(SNIFF_LEN);
    // A read error shows up again when the body is read.
    let read = (&mut *f).take(SNIFF_LEN as u64).read_to_end(&mut head);
    f.rewind()?;

    let content_type = match read {
        Ok(n) if n > 0 => imgproxy_httpheaders::detect_content_type(&head),
        _ => "",
    };

    if content_type.is_empty()
        || content_type.starts_with("text/plain")
        || content_type.starts_with("application/octet-stream")
    {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if let Some(by_ext) = name
            .rfind('.')
            .and_then(|i| mime::type_by_extension(&name[i..]))
        {
            return Ok(by_ext.to_owned());
        }
    }

    Ok(content_type.to_owned())
}

/// Go `fi.ModTime().Format(http.TimeFormat)`. The layout ends with a literal
/// "GMT", but Go fills the fields in the local time zone; ported as it is.
fn format_mod_time(t: SystemTime, tz: TimeZone) -> String {
    match ZonedDateTime::try_from(t) {
        Ok(t) => t
            .with_time_zone(tz)
            .strftime("%a, %d %b %Y %H:%M:%S GMT")
            .to_string(),
        // Outside the years -9999..=9999, which no file system reports.
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn mod_time_is_local_time_labelled_gmt() {
        let tokyo = TimeZone::fixed(jiff::tz::offset(9));

        assert_eq!(
            format_mod_time(UNIX_EPOCH, tokyo.clone()),
            "Thu, 01 Jan 1970 09:00:00 GMT"
        );
        // A time before 1970 must not panic.
        assert_eq!(
            format_mod_time(UNIX_EPOCH - Duration::from_secs(1), tokyo),
            "Thu, 01 Jan 1970 08:59:59 GMT"
        );
    }
}
