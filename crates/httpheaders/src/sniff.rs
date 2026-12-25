//! Port of Go's `http.DetectContentType`.

/// The number of bytes that [`detect_content_type`] looks at.
pub const SNIFF_LEN: usize = 512;

enum Sig {
    Exact(&'static [u8], &'static str),
    /// The pattern with `None` for the bytes that can have any value.
    Masked(&'static [Option<u8>], &'static str),
    Html(&'static [u8]),
    Xml,
    Mp4,
    Text,
}

use Sig::*;

/// `RIFF....WEBPVP` and the like: four bytes in between are the chunk size.
macro_rules! chunk {
    ($magic:literal, $kind:literal) => {{
        const PATTERN: [Option<u8>; 8 + $kind.len()] = {
            let (magic, kind): (&[u8; 4], &[u8]) = ($magic, $kind);
            let mut pattern = [None; 8 + $kind.len()];
            let mut i = 0;
            while i < 4 {
                pattern[i] = Some(magic[i]);
                i += 1;
            }
            i = 0;
            while i < kind.len() {
                pattern[8 + i] = Some(kind[i]);
                i += 1;
            }
            pattern
        };
        &PATTERN
    }};
}

const EOT: [Option<u8>; 36] = {
    let mut pattern = [None; 36];
    pattern[34] = Some(b'L');
    pattern[35] = Some(b'P');
    pattern
};

const SIGNATURES: &[Sig] = &[
    Html(b"<!DOCTYPE HTML"),
    Html(b"<HTML"),
    Html(b"<HEAD"),
    Html(b"<SCRIPT"),
    Html(b"<IFRAME"),
    Html(b"<H1"),
    Html(b"<DIV"),
    Html(b"<FONT"),
    Html(b"<TABLE"),
    Html(b"<A"),
    Html(b"<STYLE"),
    Html(b"<TITLE"),
    Html(b"<B"),
    Html(b"<BODY"),
    Html(b"<BR"),
    Html(b"<P"),
    Html(b"<!--"),
    Xml,
    Exact(b"%PDF-", "application/pdf"),
    Exact(b"%!PS-Adobe-", "application/postscript"),
    // A byte order mark counts only if at least one more byte follows.
    Masked(
        &[Some(0xfe), Some(0xff), None, None],
        "text/plain; charset=utf-16be",
    ),
    Masked(
        &[Some(0xff), Some(0xfe), None, None],
        "text/plain; charset=utf-16le",
    ),
    Masked(
        &[Some(0xef), Some(0xbb), Some(0xbf), None],
        "text/plain; charset=utf-8",
    ),
    Exact(b"\x00\x00\x01\x00", "image/x-icon"),
    Exact(b"\x00\x00\x02\x00", "image/x-icon"),
    Exact(b"BM", "image/bmp"),
    Exact(b"GIF87a", "image/gif"),
    Exact(b"GIF89a", "image/gif"),
    Masked(chunk!(b"RIFF", b"WEBPVP"), "image/webp"),
    Exact(b"\x89PNG\r\n\x1a\n", "image/png"),
    Exact(b"\xff\xd8\xff", "image/jpeg"),
    Masked(chunk!(b"FORM", b"AIFF"), "audio/aiff"),
    Exact(b"ID3", "audio/mpeg"),
    Exact(b"OggS\x00", "application/ogg"),
    Exact(b"MThd\x00\x00\x00\x06", "audio/midi"),
    Masked(chunk!(b"RIFF", b"AVI "), "video/avi"),
    Masked(chunk!(b"RIFF", b"WAVE"), "audio/wave"),
    Mp4,
    Exact(b"\x1a\x45\xdf\xa3", "video/webm"),
    Masked(&EOT, "application/vnd.ms-fontobject"),
    Exact(b"\x00\x01\x00\x00", "font/ttf"),
    Exact(b"OTTO", "font/otf"),
    Exact(b"ttcf", "font/collection"),
    Exact(b"wOFF", "font/woff"),
    Exact(b"wOF2", "font/woff2"),
    Exact(b"\x1f\x8b\x08", "application/x-gzip"),
    Exact(b"PK\x03\x04", "application/zip"),
    Exact(b"Rar!\x1a\x07\x00", "application/x-rar-compressed"),
    Exact(b"Rar!\x1a\x07\x01\x00", "application/x-rar-compressed"),
    Exact(b"\x00asm", "application/wasm"),
    Text,
];

/// Go `http.DetectContentType`: the MIME type that the first bytes of a body
/// suggest, `application/octet-stream` if they suggest none.
pub fn detect_content_type(data: &[u8]) -> &'static str {
    let data = &data[..data.len().min(SNIFF_LEN)];

    SIGNATURES
        .iter()
        .find_map(|sig| sig.detect(data))
        .unwrap_or("application/octet-stream")
}

impl Sig {
    fn detect(&self, data: &[u8]) -> Option<&'static str> {
        let trimmed = || {
            let is_space = |b: &u8| matches!(b, b'\t' | b'\n' | 0x0c | b'\r' | b' ');
            &data[data.iter().take_while(|b| is_space(b)).count()..]
        };

        match self {
            Exact(sig, ct) => data.starts_with(sig).then_some(ct),
            Masked(pattern, ct) => {
                let matches = data.len() >= pattern.len()
                    && pattern
                        .iter()
                        .zip(data)
                        .all(|(p, b)| p.is_none_or(|p| p == *b));
                matches.then_some(ct)
            }
            Html(tag) => {
                let data = trimmed();
                let matches = data.len() > tag.len()
                    && data[..tag.len()].eq_ignore_ascii_case(tag)
                    && matches!(data[tag.len()], b' ' | b'>');
                matches.then_some("text/html; charset=utf-8")
            }
            Xml => trimmed()
                .starts_with(b"<?xml")
                .then_some("text/xml; charset=utf-8"),
            Mp4 => is_mp4(data).then_some("video/mp4"),
            Text => {
                let is_binary =
                    |b: &u8| matches!(b, 0x00..=0x08 | 0x0b | 0x0e..=0x1a | 0x1c..=0x1f);
                (!trimmed().iter().any(is_binary)).then_some("text/plain; charset=utf-8")
            }
        }
    }
}

fn is_mp4(data: &[u8]) -> bool {
    if data.len() < 12 {
        return false;
    }

    let box_size = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
    if data.len() < box_size || !box_size.is_multiple_of(4) || &data[4..8] != b"ftyp" {
        return false;
    }

    // The bytes 12-15 are the version number of the major brand.
    (8..box_size)
        .step_by(4)
        .any(|st| st != 12 && &data[st..st + 3] == b"mp4")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cases of Go's `net/http/sniff_test.go` plus the image formats.
    #[test]
    fn content_types() {
        for (data, expected) in [
            (&b""[..], "text/plain; charset=utf-8"),
            (&[1, 2, 3], "application/octet-stream"),
            (b"<HtMl><bOdY>blah", "text/html; charset=utf-8"),
            (b"<HTML", "text/plain; charset=utf-8"),
            (b"   <!DOCTYPE HTML>...", "text/html; charset=utf-8"),
            (b"\n<?xml!", "text/xml; charset=utf-8"),
            (b"\n<?xml", "text/xml; charset=utf-8"),
            (b"\n<?XML!", "text/plain; charset=utf-8"),
            (b"<svg></svg>", "text/plain; charset=utf-8"),
            (b"\xfe\xff\x00h", "text/plain; charset=utf-16be"),
            (b"\xef\xbb\xbf", "text/plain; charset=utf-8"),
            (b"%PDF-1", "application/pdf"),
            (b"GIF89a...", "image/gif"),
            (b"\xff\xd8\xff", "image/jpeg"),
            (b"\x89PNG\r\n\x1a\n", "image/png"),
            (
                b"RIFFb\xb8\x00\x00WAVEfmt \x12\x00\x00\x00\x06",
                "audio/wave",
            ),
            (b"RIFF,O\n\x00AVI LIST\xc0", "video/avi"),
            (b"RIFF\x01\x02\x03\x04WEBPVP8 ", "image/webp"),
            (b"MThd\x00\x00\x00\x06\x00\x01", "audio/midi"),
            (
                b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom<\x06t\xbfmdat",
                "video/mp4",
            ),
            (
                b"\x00\x00\x00\x18ftypavif\x00\x00\x00\x00avifmif1",
                "application/octet-stream",
            ),
            (&[0; 40], "application/octet-stream"),
        ] {
            assert_eq!(detect_content_type(data), expected, "{data:?}");
        }
    }
}
