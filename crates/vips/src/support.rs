use std::ffi::CStr;
use std::sync::atomic::{AtomicU8, Ordering};

use imgproxy_imagetype::Type;

use crate::ffi;
use crate::lifecycle::Token;

const UNKNOWN: u8 = 0;
const YES: u8 = 1;
const NO: u8 = 2;

struct Cache([AtomicU8; Type::ALL.len() + 1]);

impl Cache {
    const fn new() -> Self {
        Self([const { AtomicU8::new(UNKNOWN) }; Type::ALL.len() + 1])
    }

    fn get(&self, it: Type, operation: fn(Type) -> Option<&'static CStr>) -> bool {
        let cached = &self.0[it as usize];
        match cached.load(Ordering::Relaxed) {
            UNKNOWN => {}
            value => return value == YES,
        }

        let Some(_token) = Token::acquire() else {
            return false;
        };
        let supported = operation(it).is_some_and(has_operation);
        cached.store(if supported { YES } else { NO }, Ordering::Relaxed);
        supported
    }

    fn disable(&self, it: Type) {
        self.0[it as usize].store(NO, Ordering::Relaxed);
    }

    fn reset(&self) {
        for cached in &self.0 {
            cached.store(UNKNOWN, Ordering::Relaxed);
        }
    }
}

static LOAD: Cache = Cache::new();
static SAVE: Cache = Cache::new();

/// The caller holds a [`Token`].
fn has_operation(name: &CStr) -> bool {
    // SAFETY: libvips is running and both strings are NUL-terminated.
    unsafe { ffi::vips_type_find(c"VipsOperation".as_ptr(), name.as_ptr()) != 0 }
}

pub fn supports_load(it: Type) -> bool {
    LOAD.get(it, |it| {
        Some(match it {
            Type::Jpeg => c"jpegload_source",
            Type::Jxl => c"jxlload_source",
            Type::Png => c"pngload_source",
            Type::Webp => c"webpload_source",
            Type::Gif => c"gifload_source",
            Type::Bmp => c"bmpload_source",
            Type::Ico => c"icoload_source",
            Type::Svg => c"svgload_source",
            Type::Heic | Type::Avif => c"heifload_source",
            Type::Tiff => c"tiffload_source",
            Type::Unknown => return None,
        })
    })
}

pub fn supports_save(it: Type) -> bool {
    SAVE.get(it, |it| {
        Some(match it {
            Type::Jpeg => c"jpegsave_target",
            Type::Jxl => c"jxlsave_target",
            Type::Png => c"pngsave_target",
            Type::Webp => c"webpsave_target",
            Type::Gif => c"gifsave_target",
            Type::Heic | Type::Avif => c"heifsave_target",
            Type::Bmp => c"bmpsave_target",
            Type::Tiff => c"tiffsave_target",
            Type::Ico => c"icosave_target",
            Type::Svg | Type::Unknown => return None,
        })
    })
}

/// For tests in any crate: starts libvips once per process with the default
/// config (Go `TestMain`). Tests run as threads of one process, and a second
/// `init` with other settings fails while images are alive, so tests must
/// not call `init` themselves.
pub fn init_for_tests() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let env = imgproxy_env::Env::from_pairs::<&str, &str>([]);
        crate::init(crate::Config::default(), &env).unwrap();
    });
}

/// For tests, here and in other crates (Go `testing_helpers.go`).
pub fn disable_load_support(it: Type) {
    LOAD.disable(it);
}

/// See [`disable_load_support`].
pub fn reset_load_support() {
    LOAD.reset();
}

/// See [`disable_load_support`].
pub fn disable_save_support(it: Type) {
    SAVE.disable(it);
}

/// See [`disable_load_support`].
pub fn reset_save_support() {
    SAVE.reset();
}
