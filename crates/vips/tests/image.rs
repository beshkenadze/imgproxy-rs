mod common;

use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread;

use common::{fixture, init, init_for_errors};
use imgproxy_color::Rgb;
use imgproxy_imagetype::Type;
use imgproxy_vips::{CleanupGuard, Image, Interpretation, VipsError};

#[derive(Default)]
struct Calls {
    bytes: AtomicUsize,
    seeks: AtomicUsize,
    drops: AtomicUsize,
}

struct CountingReader {
    inner: Cursor<Vec<u8>>,
    calls: Arc<Calls>,
}

impl Read for CountingReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.calls.bytes.fetch_add(n, SeqCst);
        Ok(n)
    }
}

impl Seek for CountingReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.calls.seeks.fetch_add(1, SeqCst);
        self.inner.seek(pos)
    }
}

impl Drop for CountingReader {
    fn drop(&mut self) {
        self.calls.drops.fetch_add(1, SeqCst);
    }
}

fn load(reader: impl Read + Seek + Send + 'static, imgtype: Type) -> Image {
    let mut img = Image::new();
    img.load(reader, imgtype, 1.0, 0, 1).unwrap();
    img
}

/// A 200x100 RGB image, bigger than one read of a libvips source.
fn big_image() -> Image {
    let mut img = load(fixture("test1.png"), Type::Png);
    img.resize(20.0, 10.0).unwrap();
    img.copy_memory().unwrap();
    img
}

fn round_trip(imgtype: Type, magic: &[u8]) {
    init();

    let encoded = big_image().save(imgtype, 90).unwrap();
    assert!(encoded.starts_with(magic));

    let calls = Arc::new(Calls::default());
    let mut img = load(
        CountingReader {
            inner: Cursor::new(encoded.to_vec()),
            calls: calls.clone(),
        },
        imgtype,
    );
    assert_eq!((img.width(), img.height()), (200, 100));

    img.resize(0.5, 0.5).unwrap();
    assert_eq!((img.width(), img.height()), (100, 50));
    assert_eq!(img.get_int(c"imgproxy-scaled-down").unwrap(), 1);

    let out = img.save(imgtype, 90).unwrap();
    assert!(out.starts_with(magic));
    // A failed seek would switch libvips to the pipe mode silently.
    assert!(calls.seeks.load(SeqCst) > 0);
    assert!(calls.bytes.load(SeqCst) >= encoded.len() / 2);

    assert_eq!(calls.drops.load(SeqCst), 0);
    img.clear();
    assert_eq!(calls.drops.load(SeqCst), 1);

    // `out` outlives the image.
    let again = load(Cursor::new(out), imgtype);
    assert_eq!((again.width(), again.height()), (100, 50));
}

#[test]
fn round_trip_jpeg() {
    round_trip(Type::Jpeg, b"\xff\xd8\xff");
}

#[test]
fn round_trip_png() {
    round_trip(Type::Png, b"\x89PNG\r\n\x1a\n");
}

#[test]
fn round_trip_webp() {
    round_trip(Type::Webp, b"RIFF");
}

#[test]
fn round_trip_keeps_png_pixels() {
    init();

    // A sequential source can be read only once.
    let mut img = load(fixture("test1.png"), Type::Png);
    img.copy_memory().unwrap();
    let bmp = img.save(Type::Bmp, 0).unwrap();
    let png = img.save(Type::Png, 0).unwrap();
    let again = load(Cursor::new(png), Type::Png);
    assert_eq!(&*again.save(Type::Bmp, 0).unwrap(), &*bmp);
}

#[test]
fn write_to_memory() {
    init();

    let pixels = big_image().write_to_memory().unwrap();
    assert_eq!(pixels.len(), 200 * 100 * 3);
}

#[test]
fn shrink_on_load() {
    init();

    let jpeg = big_image().save(Type::Jpeg, 90).unwrap();
    let mut img = Image::new();
    img.load(Cursor::new(jpeg), Type::Jpeg, 2.0, 0, 1).unwrap();
    assert_eq!((img.width(), img.height()), (100, 50));
}

#[test]
fn unsupported_types() {
    init();

    let mut img = Image::new();
    let err = img.load(fixture("test1.png"), Type::Unknown, 1.0, 0, 1);
    assert_eq!(
        err.unwrap_err().to_string(),
        "Usupported image type to load"
    );
    let err = img.load_thumbnail(fixture("test1.png"), Type::Png);
    assert_eq!(
        err.unwrap_err().to_string(),
        "Usupported image type to load thumbnail"
    );
    let img = load(fixture("test1.png"), Type::Png);
    assert_eq!(
        img.save(Type::Svg, 90).unwrap_err().to_string(),
        "Usupported image type to save"
    );
}

#[test]
fn broken_image_is_unprocessable_and_keeps_the_old_image() {
    let _lock = init_for_errors();

    let mut img = load(fixture("test1.png"), Type::Png);
    let err = img
        .load(Cursor::new(b"not a jpeg".to_vec()), Type::Jpeg, 1.0, 0, 1)
        .unwrap_err();

    assert!(err.is::<VipsError>());
    assert_eq!(err.status_code(), 422, "{err}");
    assert_eq!(err.public_message(), "Broken or unsupported image");
    assert_eq!(img.width(), 10);
}

enum Failure {
    Error,
    Panic,
    BadLength,
}

struct FailingReader(Failure, Arc<Calls>);

impl Read for FailingReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0 {
            Failure::Error => Err(io::Error::other("connection lost")),
            Failure::Panic => panic!("test panic in a reader"),
            Failure::BadLength => Ok(buf.len() + 1),
        }
    }
}

impl Seek for FailingReader {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Ok(0)
    }
}

impl Drop for FailingReader {
    fn drop(&mut self) {
        self.1.drops.fetch_add(1, SeqCst);
    }
}

#[test]
fn reader_failures_become_errors() {
    let _lock = init_for_errors();

    for (failure, message) in [
        (
            Failure::Error,
            "imgproxyReaderRead: error reading from imgproxy source: connection lost",
        ),
        (Failure::Panic, "imgproxyReaderRead: the reader panicked"),
        (
            Failure::BadLength,
            "imgproxyReaderRead: the reader returned a bad length",
        ),
    ] {
        let calls = Arc::new(Calls::default());
        let err = Image::new()
            .load(FailingReader(failure, calls.clone()), Type::Png, 1.0, 0, 1)
            .unwrap_err()
            .to_string();
        assert!(err.contains(message), "{err}");
        assert_eq!(calls.drops.load(SeqCst), 1);
    }
}

#[test]
fn metadata() {
    let _lock = init_for_errors();
    let mut img = load(fixture("test1.png"), Type::Png);

    img.set_int(c"test-int", -7);
    assert_eq!(img.get_int(c"test-int").unwrap(), -7);
    assert_eq!(img.get_int_default(c"test-int", 1).unwrap(), -7);
    assert_eq!(img.get_int_default(c"missing", 1).unwrap(), 1);
    assert!(img.get_int(c"missing").is_err());

    img.set_double(c"test-double", 1.5);
    assert_eq!(img.get_double(c"test-double").unwrap(), 1.5);
    assert_eq!(img.get_double_default(c"missing", 2.5).unwrap(), 2.5);

    img.set_int_slice(c"delay", &[10, 20, 30]);
    assert_eq!(img.get_int_slice(c"delay").unwrap(), [10, 20, 30]);
    assert_eq!(img.get_int_slice_default(c"missing", vec![1]).unwrap(), [1]);
    assert!(img.get_int_slice(c"test-int").is_err());

    img.set_blob(c"test-blob", b"a\0b");
    img.set_blob(c"empty-blob", b"");
    assert_eq!(img.get_blob(c"test-blob").unwrap(), b"a\0b");
    assert!(img.get_blob(c"empty-blob").is_err());
    assert!(img.get_blob(c"test-int").is_err());

    assert!(!img.is_animated());
    assert_eq!(img.pages(), 1);
    img.set_int(c"loop", 0);
    img.set_int(c"n-pages", 3);
    assert!(img.is_animated());
    assert_eq!(img.pages(), 3);
    img.remove_animation().unwrap();
    assert!(!img.is_animated());

    img.strip(false).unwrap();
    assert!(img.get_int(c"test-int").is_err());
}

#[test]
fn geometry_operations() {
    init();
    let mut img = big_image();

    img.crop(10, 10, 120, 60).unwrap();
    assert_eq!((img.width(), img.height()), (120, 60));

    img.set_int(c"orientation", 6);
    assert_eq!(img.orientation(), 6);
    img.rotate(90).unwrap();
    assert_eq!((img.width(), img.height()), (60, 120));
    assert_eq!(img.orientation(), 1);

    img.flip(true, true).unwrap();
    img.smart_crop(50, 50).unwrap();
    assert!(!img.has_alpha());
    img.embed(80, 70, 5, 5).unwrap();
    assert_eq!((img.width(), img.height()), (80, 70));
    assert!(img.has_alpha());
    img.flatten(Rgb::RED).unwrap();
    assert!(!img.has_alpha());
    // The embedded area is not red, the border around it is.
    img.trim(10.0, true, Rgb::BLACK, false, false).unwrap();
    assert_eq!((img.width(), img.height()), (50, 50));

    img.replicate(120, 110, true).unwrap();
    assert_eq!((img.width(), img.height()), (120, 110));
    img.apply_filters(1.0, 1.0, 7).unwrap();
    img.line_cache(16).unwrap();
    img.copy_memory().unwrap();
    assert_eq!((img.width(), img.height()), (120, 110));
}

#[test]
fn colours_and_profiles() {
    init();
    let mut img = big_image();

    assert_eq!(img.interpretation(), Interpretation::SRGB);
    assert!(img.is_rgb() && !img.is_linear());
    img.backup_colour_profile();
    img.import_colour_profile();
    assert!(!img.colour_profile_imported());
    img.linear_colourspace().unwrap();
    assert!(img.is_linear());
    img.rgb_colourspace().unwrap();
    img.cast_uchar().unwrap();
    img.rad2float().unwrap();
    img.export_colour_profile();
    img.transform_colour_profile_to_standard();
    img.remove_colour_profile();
    img.restore_colour_profile();
    img.strip_all().unwrap();
    assert_eq!(img.guess_interpretation(), Interpretation::SRGB);
    img.copy_memory().unwrap();
}

#[test]
fn several_images() {
    init();
    let mut img = big_image();

    let frames: Vec<Image> = (0..4)
        .map(|i| img.extract(0, i * 25, 200, 25).unwrap())
        .collect();
    let mut joined = Image::new();
    joined.arrayjoin(&frames).unwrap();
    drop(frames);
    assert_eq!((joined.width(), joined.height()), (200, 100));
    joined.copy_memory().unwrap();
    assert_eq!(
        &*joined.save(Type::Bmp, 0).unwrap(),
        &*img.save(Type::Bmp, 0).unwrap()
    );

    let watermark = load(fixture("test1.png"), Type::Png);
    img.apply_watermark(&watermark, 5, 5, 0.5).unwrap();
    drop(watermark);
    img.copy_memory().unwrap();
    assert_eq!((img.width(), img.bands()), (200, 3));

    let mut other = load(fixture("test1.jpg"), Type::Jpeg);
    img.swap(&mut other);
    assert_eq!((img.width(), other.width()), (10, 200));
}

#[test]
fn support() {
    init();

    for it in [Type::Jpeg, Type::Png, Type::Webp, Type::Bmp, Type::Ico] {
        assert!(imgproxy_vips::supports_load(it), "{it:?}");
        assert!(imgproxy_vips::supports_save(it), "{it:?}");
    }
    assert!(!imgproxy_vips::supports_save(Type::Svg));
    assert!(!imgproxy_vips::supports_load(Type::Unknown));

    imgproxy_vips::disable_load_support(Type::Webp);
    imgproxy_vips::disable_save_support(Type::Webp);
    assert!(!imgproxy_vips::supports_load(Type::Webp));
    assert!(!imgproxy_vips::supports_save(Type::Webp));
    imgproxy_vips::reset_load_support();
    imgproxy_vips::reset_save_support();
    assert!(imgproxy_vips::supports_load(Type::Webp));
    assert!(imgproxy_vips::supports_save(Type::Webp));
}

#[test]
fn health_and_stats() {
    let _lock = init_for_errors();

    imgproxy_vips::health().unwrap();
    assert_eq!(imgproxy_vips::gif_resolution_limit(), 536_870_911);

    let _img = big_image();
    assert!(imgproxy_vips::stats::memory() > 0.0);
    assert!(imgproxy_vips::stats::memory_highwater() >= imgproxy_vips::stats::memory());
    assert!(imgproxy_vips::stats::allocs() > 0.0);
}

/// Requests on many threads, each with its own cleanup, and lazy images that
/// are finished on another thread.
#[test]
fn concurrent_requests() {
    let _lock = init_for_errors();
    let expected = {
        let mut img = load(fixture("test1.jpg"), Type::Jpeg);
        img.resize(5.0, 5.0).unwrap();
        Arc::new(img.save(Type::Png, 0).unwrap())
    };

    let threads: Vec<_> = (0..8)
        .map(|_| {
            let expected = expected.clone();
            thread::spawn(move || {
                for _ in 0..20 {
                    let _cleanup = CleanupGuard::new();
                    let mut img = load(fixture("test1.jpg"), Type::Jpeg);
                    img.resize(5.0, 5.0).unwrap();
                    let out = thread::spawn(move || {
                        let _cleanup = CleanupGuard::new();
                        let img = img;
                        img.save(Type::Png, 0).unwrap()
                    });
                    assert_eq!(&*out.join().unwrap(), &**expected);
                }
            })
        })
        .collect();

    for thread in threads {
        thread.join().unwrap();
    }
}

#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl io::Write for LogBuffer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn libvips_warnings_are_logged() {
    let _lock = init_for_errors();

    let log = LogBuffer::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();

    tracing::subscriber::with_default(subscriber, || {
        let reader = FailingReader(Failure::Error, Arc::default());
        assert!(Image::new().load(reader, Type::Png, 1.0, 0, 1).is_err());
    });

    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(
        log.lines().any(|line| line.contains("WARN")
            && line.contains("not enough data")
            && line.contains("source=\"VIPS\"")),
        "{log}"
    );
}
