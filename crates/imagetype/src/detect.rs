use std::error::Error as StdError;
use std::io::{self, ErrorKind, Read};

use imgproxy_base::errctx::{Error, Result};
use imgproxy_bufreader::{ReadPeeker, Reader};
use imgproxy_xmlparser::{Decoder, SyntaxError, Token};

use crate::Type;
use crate::errors::{type_detection_error, unknown_format_error};
use crate::raw::is_raw_ext_or_mime;

/// How many bytes of the source the detectors may read.
const MAX_DETECTION_LIMIT: u64 = 32 * 1024;

const TIFF_LE: &[u8] = b"II*\x00";
const TIFF_BE: &[u8] = b"MM\x00*";

enum Detector {
    /// `?` in a signature matches any byte.
    MagicBytes(Type, &'static [&'static [u8]]),
    Func(fn(&mut dyn ReadPeeker, &str, &str) -> Result<Type>),
}

/// Go sorts its registry by priority: magic bytes (-1) in the order of
/// registration, TIFF (80), SVG (100).
///
/// "Naked" JXL and ICO signatures are too short to be reliable, but only a
/// full decode could tell more.
static DETECTORS: &[Detector] = &[
    Detector::MagicBytes(Type::Jpeg, &[b"\xff\xd8"]),
    Detector::MagicBytes(Type::Jxl, &[b"\xff\x0a"]),
    Detector::MagicBytes(Type::Jxl, &[b"\x00\x00\x00\x0cJXL \r\n\x87\n"]),
    Detector::MagicBytes(Type::Png, &[b"\x89PNG\r\n\x1a\n"]),
    Detector::MagicBytes(Type::Webp, &[b"RIFF????WEBP"]),
    Detector::MagicBytes(Type::Gif, &[b"GIF8?a"]),
    Detector::MagicBytes(Type::Ico, &[b"\x00\x00\x01\x00"]),
    Detector::MagicBytes(
        Type::Heic,
        &[
            b"????ftypheic",
            b"????ftypheix",
            b"????ftyphevc",
            b"????ftypheim",
            b"????ftypheis",
            b"????ftyphevm",
            b"????ftyphevs",
            b"????ftypmif1",
        ],
    ),
    Detector::MagicBytes(Type::Avif, &[b"????ftypavif"]),
    Detector::MagicBytes(Type::Bmp, &[b"BM"]),
    Detector::Func(is_tiff),
    Detector::Func(is_svg),
];

impl Detector {
    fn run(&self, r: &mut dyn ReadPeeker, ct: &str, ext: &str) -> Result<Type> {
        match self {
            Detector::MagicBytes(typ, signatures) => {
                for sig in *signatures {
                    if has_magic_bytes(r.peek(sig.len())?, sig) {
                        return Ok(*typ);
                    }
                }
                Ok(Type::Unknown)
            }
            Detector::Func(f) => f(r, ct, ext),
        }
    }
}

/// Detects the image type by the first 32 KiB of `r`.
///
/// `ct` is the content type and `ext` the file extension with the dot; both
/// can be empty. They only tell RAW images from TIFF.
///
/// Fails with [`UnknownFormatError`](crate::UnknownFormatError) if the format
/// is not supported and with [`TypeDetectionError`](crate::TypeDetectionError)
/// if `r` fails.
pub fn detect(r: impl Read, ct: &str, ext: &str) -> Result<Type> {
    detect_with(DETECTORS, r, ct, ext)
}

fn detect_with(detectors: &[Detector], r: impl Read, ct: &str, ext: &str) -> Result<Type> {
    let mut br = Reader::new(r.take(MAX_DETECTION_LIMIT));

    for detector in detectors {
        br.rewind();
        match detector.run(&mut br, ct, ext) {
            Ok(Type::Unknown) => {}
            Ok(typ) => return Ok(typ),
            Err(err) if is_eof(&err) => {}
            Err(err) => return Err(type_detection_error(err)),
        }
    }

    Err(unknown_format_error())
}

/// Go `IsTIFF`. RAW files can have the TIFF signature, so the ones known by
/// the content type or the extension are not TIFF.
pub fn is_tiff(r: &mut dyn ReadPeeker, ct: &str, ext: &str) -> Result<Type> {
    let b = r.peek(TIFF_LE.len())?;

    if (has_magic_bytes(b, TIFF_LE) || has_magic_bytes(b, TIFF_BE)) && !is_raw_ext_or_mime(ct, ext)
    {
        return Ok(Type::Tiff);
    }

    Ok(Type::Unknown)
}

/// Go `IsSVG`: looks for an `svg` start element, at any depth. Malformed or
/// truncated XML is not an error, just not an SVG.
pub fn is_svg(r: &mut dyn ReadPeeker, _ct: &str, _ext: &str) -> Result<Type> {
    let mut dec = Decoder::new(r);

    loop {
        match dec.token() {
            Ok(Some(Token::StartElement(el))) if el.name.local() == b"svg" => {
                return Ok(Type::Svg);
            }
            Ok(Some(_)) => {}
            Ok(None) => return Ok(Type::Unknown),
            Err(err) if is_eof(&err) || err.is::<SyntaxError>() => return Ok(Type::Unknown),
            Err(err) => return Err(err),
        }
    }
}

/// Go's `errors.Is` for `io.EOF` and `io.ErrUnexpectedEOF`, which are one kind
/// in Rust.
fn is_eof(err: &Error) -> bool {
    let mut current: Option<&(dyn StdError + 'static)> = Some(err.inner());

    while let Some(err) = current {
        if let Some(err) = err.downcast_ref::<io::Error>()
            && err.kind() == ErrorKind::UnexpectedEof
        {
            return true;
        }
        current = err.source();
    }

    false
}

fn has_magic_bytes(data: &[u8], magic: &[u8]) -> bool {
    data.len() >= magic.len() && magic.iter().zip(data).all(|(m, d)| m == d || *m == b'?')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TypeDetectionError, UnknownFormatError};

    struct FailingReader(ErrorKind);

    impl Read for FailingReader {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
    }

    fn svg(data: &[u8]) -> Type {
        is_svg(&mut Reader::new(data), "", "").unwrap()
    }

    /// The Go test reads `testdata/test-images`, a submodule that is not
    /// checked out. The formats without a file here are in
    /// `detect_signatures`.
    #[test]
    fn detect_files() {
        let tests: [(&[u8], &str, Type); 6] = [
            (include_bytes!("../testdata/test1.jpg"), ".jpg", Type::Jpeg),
            (include_bytes!("../testdata/test1.png"), ".png", Type::Png),
            (include_bytes!("../testdata/test1.svg"), ".svg", Type::Svg),
            (
                include_bytes!("../testdata/ico-bad1.ico"),
                ".ico",
                Type::Ico,
            ),
            (
                include_bytes!("../testdata/bmp-16bpp-rgb555-bi_rgb.bmp"),
                ".bmp",
                Type::Bmp,
            ),
            (
                include_bytes!("../testdata/tiff-5-bands.tif"),
                ".tif",
                Type::Tiff,
            ),
        ];

        for (data, ext, want) in tests {
            assert_eq!(detect(data, "", ext).unwrap(), want, "{ext}");
        }
    }

    #[test]
    fn detect_signatures() {
        let tests: [(&[u8], Type); 18] = [
            (b"\xff\xd8", Type::Jpeg),
            (b"\xff\x0a", Type::Jxl),
            (
                &[
                    0x00, 0x00, 0x00, 0x0C, 0x4A, 0x58, 0x4C, 0x20, 0x0D, 0x0A, 0x87, 0x0A,
                ],
                Type::Jxl,
            ),
            (b"\x89PNG\r\n\x1a\n", Type::Png),
            (b"RIFF\x01\x02\x03\x04WEBPVP8 ", Type::Webp),
            (b"GIF87a", Type::Gif),
            (b"GIF89a", Type::Gif),
            (&[0, 0, 1, 0], Type::Ico),
            (b"\x00\x00\x00\x18ftypheic", Type::Heic),
            (b"\x00\x00\x00\x18ftypheix", Type::Heic),
            (b"\x00\x00\x00\x18ftyphevc", Type::Heic),
            (b"\x00\x00\x00\x18ftypheim", Type::Heic),
            (b"\x00\x00\x00\x18ftypheis", Type::Heic),
            (b"\x00\x00\x00\x18ftyphevm", Type::Heic),
            (b"\x00\x00\x00\x18ftyphevs", Type::Heic),
            (b"\x00\x00\x00\x18ftypmif1", Type::Heic),
            (b"\x00\x00\x00\x18ftypavif", Type::Avif),
            (b"MM\x00*", Type::Tiff),
        ];

        for (data, want) in tests {
            let name = data.escape_ascii();
            assert_eq!(detect(data, "", "").unwrap(), want, "{name}");
        }
    }

    #[test]
    fn detect_raw_is_not_tiff() {
        let data = b"II*\x00\x10\x00\x00\x00CR\x02\x00";

        for (ct, ext) in [("", ".CR2"), ("", ".cr2"), ("image/x-canon-cr2", "")] {
            let err = detect(&data[..], ct, ext).unwrap_err();
            assert!(err.is::<UnknownFormatError>());
        }
        assert_eq!(detect(&data[..], "image/tiff", ".tif").unwrap(), Type::Tiff);
    }

    #[test]
    fn detect_unknown_format() {
        for data in [&b""[..], b"\xff", b"hello world, hello world"] {
            let err = detect(data, "", "").unwrap_err();
            assert!(err.is::<UnknownFormatError>());
            assert_eq!(err.to_string(), "Source image type not supported");
            assert_eq!(err.status_code(), 422);
            assert_eq!(err.public_message(), "Invalid source image");
            assert!(!err.should_report());
        }
    }

    #[test]
    fn detect_reads_no_more_than_the_limit() {
        let svg_after = |spaces: usize| [vec![b' '; spaces], b"<svg>".to_vec()].concat();
        let limit = MAX_DETECTION_LIMIT as usize;

        assert_eq!(
            detect(&svg_after(limit - 5)[..], "", "").unwrap(),
            Type::Svg
        );
        assert!(detect(&svg_after(limit - 4)[..], "", "").is_err());
    }

    #[test]
    fn detectors_run_in_order() {
        let detectors = [
            Detector::MagicBytes(Type::Gif, &[b"nope", b"?b"]),
            Detector::Func(|_, _, _| Ok(Type::Unknown)),
            Detector::Func(|_, _, _| Ok(Type::Png)),
            Detector::Func(|_, _, _| Ok(Type::Jpeg)),
        ];

        assert_eq!(
            detect_with(&detectors, &b"abcd"[..], "", "").unwrap(),
            Type::Gif
        );
        assert_eq!(
            detect_with(&detectors, &b"efgh"[..], "", "").unwrap(),
            Type::Png
        );
    }

    #[test]
    fn detection_error_returns() {
        const JPEG: Detector = Detector::Func(|_, _, _| Ok(Type::Jpeg));

        let eof = Detector::Func(|_, _, _| Err(io::Error::from(ErrorKind::UnexpectedEof).into()));
        assert_eq!(
            detect_with(&[eof, JPEG], io::empty(), "", "").unwrap(),
            Type::Jpeg
        );

        let broken = Detector::Func(|_, _, _| Err(io::Error::from(ErrorKind::BrokenPipe).into()));
        let err = detect_with(&[broken, JPEG], io::empty(), "", "").unwrap_err();
        let source = err.downcast_ref::<TypeDetectionError>().unwrap().source();
        let source = source.unwrap().downcast_ref::<io::Error>().unwrap();
        assert_eq!(source.kind(), ErrorKind::BrokenPipe);
        assert_eq!(err.to_string(), "failed to detect image type: broken pipe");
        assert_eq!(err.status_code(), 422);
        assert_eq!(err.public_message(), "Failed to detect source image type");
        assert!(!err.should_report());
    }

    #[test]
    fn detection_error_replaces_the_context_of_the_reader_error() {
        struct TimedOut;

        impl Read for TimedOut {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(Error::text("timed out").with_status_code(504).into())
            }
        }

        let err = detect(TimedOut, "", "").unwrap_err();
        assert!(err.is::<TypeDetectionError>());
        assert_eq!(err.to_string(), "failed to detect image type: timed out");
        assert_eq!(err.status_code(), 422);
    }

    #[test]
    fn svg_detect_success() {
        assert_eq!(
            svg(br#"<svg xmlns="http://www.w3.org/2000/svg"></svg>"#),
            Type::Svg
        );
        assert_eq!(
            svg(br#"<svg:svg xmlns:svg="http://www.w3.org/2000/svg"></svg:svg>"#),
            Type::Svg
        );
        assert_eq!(
            svg(br#"<svg xmlns="http://www.w3.org/2000/svg">SomethingSomething..."#),
            Type::Svg
        );
    }

    #[test]
    fn svg_detect_not_svg() {
        for data in [
            &b"<html><body>Not an SVG</body></html>"[..],
            br#"<?xml version="1.0" encoding="UTF-8"?><not-svg></not-svg>"#,
            b"<!-- Only comments -->",
            &[0x42, 0x4D, 0x3C, 0x3F, 0x78, 0x6D, 0x6C, 0x20],
        ] {
            assert_eq!(svg(data), Type::Unknown);
        }
    }

    #[test]
    fn svg_detect_error() {
        let mut r = Reader::new(FailingReader(ErrorKind::UnexpectedEof));
        assert_eq!(is_svg(&mut r, "", "").unwrap(), Type::Unknown);

        let mut r = Reader::new(FailingReader(ErrorKind::BrokenPipe));
        let err = is_svg(&mut r, "", "").unwrap_err();
        let err = err.downcast_ref::<io::Error>().unwrap();
        assert_eq!(err.kind(), ErrorKind::BrokenPipe);
    }
}
