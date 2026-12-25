use std::ffi::{CStr, c_int};
use std::io::{Read, Seek};
use std::ptr::{self, NonNull};
use std::{fmt, slice};

use imgproxy_base::errctx::Result;
use imgproxy_color::Rgb;
use imgproxy_imagetype::Type;

use crate::config::{new_load_options, new_save_options};
use crate::errors::{last_error, new_vips_error};
use crate::interpretation::Interpretation;
use crate::lifecycle::Token;
use crate::save_buffer::EncodedImage;
use crate::source::Source;
use crate::{ffi, gbool};

/// A libvips image, empty until [`Image::load`] succeeds.
///
/// Methods replace the image in place; on error it stays as it was. Except for
/// `load`, `load_thumbnail`, `arrayjoin`, `swap` and `clear`, they panic on an
/// empty image.
///
/// Images are lazy: a broken file can load well and fail in a later
/// [`Image::copy_memory`] or [`Image::save`].
#[derive(Default)]
pub struct Image(Option<Loaded>);

struct Loaded {
    ptr: NonNull<ffi::VipsImage>,
    _token: Token,
}

// SAFETY: libvips images can move between threads, their reference counts are
// atomic, and the reader behind them is `Send`. Images that share an upstream
// image on different threads are fine too: libvips evaluates pixels through
// per-thread regions, and every derived image has its own copy of the metadata.
// `Image` is not `Sync`, because libvips does not lock the metadata.
unsafe impl Send for Loaded {}

impl Drop for Loaded {
    fn drop(&mut self) {
        // SAFETY: `Loaded` owns this reference, and the token is dropped later.
        unsafe { ffi::unref_image(self.ptr.as_ptr()) }
    }
}

fn c_rgb(c: Rgb) -> ffi::RGB {
    ffi::RGB {
        r: c.r.into(),
        g: c.g.into(),
        b: c.b.into(),
    }
}

/// Metadata names are `&CStr`: write them as `c"n-pages"`.
///
/// SAFETY of the `unsafe` blocks below: [`Image::raw`] returns a valid image
/// that lives for the whole call, names are NUL-terminated, libvips copies the
/// names and the values it is given, and an operation that returns 0 has stored
/// an owned reference in its output.
impl Image {
    pub fn new() -> Self {
        Self::default()
    }

    fn raw(&self) -> *mut ffi::VipsImage {
        self.0.as_ref().expect("the image is empty").ptr.as_ptr()
    }

    /// Takes over the reference to `ptr`.
    fn replace(&mut self, ptr: *mut ffi::VipsImage, token: Token) {
        self.0 = Some(Loaded {
            ptr: NonNull::new(ptr).expect("a successful libvips operation returns an image"),
            _token: token,
        });
    }

    /// Runs a shim operation on the image and replaces the image with its
    /// output.
    fn apply(
        &mut self,
        f: impl FnOnce(*mut ffi::VipsImage, *mut *mut ffi::VipsImage) -> c_int,
    ) -> Result<()> {
        let mut tmp = ptr::null_mut();

        if f(self.raw(), &mut tmp) != 0 {
            return Err(last_error());
        }

        self.replace(tmp, Token::require()?);
        Ok(())
    }

    fn apply_or_warn(
        &mut self,
        msg: &'static str,
        f: impl FnOnce(*mut ffi::VipsImage, *mut *mut ffi::VipsImage) -> c_int,
    ) {
        if let Err(error) = self.apply(f) {
            tracing::warn!(%error, "{msg}");
        }
    }

    pub fn width(&self) -> i64 {
        unsafe { ffi::vips_image_get_width(self.raw()).into() }
    }

    pub fn height(&self) -> i64 {
        unsafe { ffi::vips_image_get_height(self.raw()).into() }
    }

    pub fn bands(&self) -> i64 {
        unsafe { ffi::vips_image_get_bands(self.raw()).into() }
    }

    pub fn page_height(&self) -> i64 {
        unsafe { ffi::vips_image_get_page_height(self.raw()).into() }
    }

    /// The number of pages in the image file, not in the loaded image: see
    /// [`Image::pages_loaded`].
    pub fn pages(&self) -> i64 {
        self.get_int_default(c"n-pages", 1).unwrap_or(1)
    }

    pub fn pages_loaded(&self) -> i64 {
        self.height() / self.page_height()
    }

    /// Loads an image of the format `imgtype` from `reader`, which must be at
    /// its start. The reader lives until the last image made from it is
    /// dropped.
    pub fn load(
        &mut self,
        reader: impl Read + Seek + Send + 'static,
        imgtype: Type,
        shrink: f64,
        page: i64,
        pages: i64,
    ) -> Result<()> {
        let load = match imgtype {
            Type::Jpeg => ffi::vips_jpegload_source_go,
            Type::Jxl => ffi::vips_jxlload_source_go,
            Type::Png => ffi::vips_pngload_source_go,
            Type::Webp => ffi::vips_webpload_source_go,
            Type::Gif => ffi::vips_gifload_source_go,
            Type::Svg => ffi::vips_svgload_source_go,
            Type::Heic | Type::Avif => ffi::vips_heifload_source_go,
            Type::Tiff => ffi::vips_tiffload_source_go,
            Type::Bmp => ffi::vips_bmpload_source_go,
            Type::Ico => ffi::vips_icoload_source_go,
            Type::Unknown => return Err(new_vips_error("Usupported image type to load")),
        };

        self.load_with(reader, load, new_load_options(shrink, page, pages))?;

        if imgtype == Type::Tiff {
            self.apply_or_warn("Can't fix TIFF", |img, out| unsafe {
                ffi::vips_fix_float_tiff(img, out)
            });
        }

        Ok(())
    }

    pub fn load_thumbnail(
        &mut self,
        reader: impl Read + Seek + Send + 'static,
        imgtype: Type,
    ) -> Result<()> {
        if !matches!(imgtype, Type::Heic | Type::Avif) {
            return Err(new_vips_error("Usupported image type to load thumbnail"));
        }

        let mut options = new_load_options(1.0, 0, 1);
        options.Thumbnail = 1;

        self.load_with(reader, ffi::vips_heifload_source_go, options)
    }

    fn load_with(
        &mut self,
        reader: impl Read + Seek + Send + 'static,
        load: unsafe extern "C" fn(
            *mut ffi::VipsImgproxySource,
            *mut *mut ffi::VipsImage,
            ffi::ImgproxyLoadOptions,
        ) -> c_int,
        options: ffi::ImgproxyLoadOptions,
    ) -> Result<()> {
        let token = Token::require()?;
        let source = Source::new(reader);
        let mut tmp = ptr::null_mut();

        if unsafe { load(source.as_ptr(), &mut tmp, options) } != 0 {
            return Err(last_error());
        }

        self.replace(tmp, token);
        Ok(())
    }

    /// `quality` is ignored by the formats that have none.
    pub fn save(&self, imgtype: Type, quality: i64) -> Result<EncodedImage> {
        let img = self.raw();
        let quality = quality as c_int;
        let options = new_save_options();
        let token = Token::require()?;

        let target = NonNull::new(unsafe { ffi::vips_target_new_to_memory() })
            .ok_or_else(last_error)?
            .as_ptr();

        let res = unsafe {
            match imgtype {
                Type::Jpeg => ffi::vips_jpegsave_go(img, target, quality, options),
                Type::Jxl => ffi::vips_jxlsave_go(img, target, quality, options),
                Type::Png => ffi::vips_pngsave_go(img, target, options),
                Type::Webp => ffi::vips_webpsave_go(img, target, quality, options),
                Type::Gif => ffi::vips_gifsave_go(img, target, options),
                Type::Heic => ffi::vips_heifsave_go(img, target, quality, options),
                Type::Avif => ffi::vips_avifsave_go(img, target, quality, options),
                Type::Tiff => ffi::vips_tiffsave_go(img, target, quality, options),
                Type::Bmp => ffi::vips_bmpsave_target_go(img, target, options),
                Type::Ico => ffi::vips_icosave_target_go(img, target, options),
                Type::Svg | Type::Unknown => {
                    ffi::vips_unref_target(target);
                    return Err(new_vips_error("Usupported image type to save"));
                }
            }
        };

        if res != 0 {
            unsafe { ffi::vips_unref_target(target) };
            return Err(last_error());
        }

        // SAFETY: the saver has completed the target, and we own it.
        Ok(unsafe { EncodedImage::from_target(NonNull::new_unchecked(target), token) })
    }

    pub fn clear(&mut self) {
        self.0 = None;
    }

    pub fn line_cache(&mut self, lines: i64) -> Result<()> {
        self.apply(|img, out| unsafe { ffi::vips_linecache_seq(img, out, lines as _) })
    }

    /// Replaces the image, which may be empty, with the images of `images`
    /// joined from top to bottom.
    ///
    /// # Panics
    ///
    /// If `images` is empty.
    pub fn arrayjoin(&mut self, images: &[Image]) -> Result<()> {
        assert!(!images.is_empty(), "no images to join");

        let mut raw: Vec<_> = images.iter().map(Image::raw).collect();
        let mut tmp = ptr::null_mut();

        if unsafe { ffi::vips_arrayjoin_go(raw.as_mut_ptr(), &mut tmp, raw.len() as _) } != 0 {
            return Err(last_error());
        }

        self.replace(tmp, Token::require()?);
        Ok(())
    }

    pub fn swap(&mut self, other: &mut Image) {
        std::mem::swap(self, other);
    }

    pub fn is_animated(&self) -> bool {
        unsafe { ffi::vips_image_is_animated(self.raw()) > 0 }
    }

    /// Removes all animation-related data from the image, making it a static
    /// image. The frames that are already loaded stay stacked vertically.
    pub fn remove_animation(&mut self) -> Result<()> {
        self.apply(|img, out| unsafe { ffi::vips_image_remove_animation(img, out) })
    }

    pub fn has_alpha(&self) -> bool {
        unsafe { ffi::vips_image_hasalpha(self.raw()) > 0 }
    }

    fn has_field(&self, name: &CStr) -> bool {
        unsafe { ffi::vips_image_get_typeof(self.raw(), name.as_ptr()) != 0 }
    }

    /// Fails if the field exists with another type. For such a field
    /// `vips_image_get_array_int` and `vips_image_get_blob` can convert the
    /// value and return a pointer into the temporary that they have just freed.
    fn require_type(&self, name: &CStr, gtype: ffi::GType) -> Result<()> {
        let actual = unsafe { ffi::vips_image_get_typeof(self.raw(), name.as_ptr()) };

        if actual != 0 && actual != gtype {
            return Err(new_vips_error(format!(
                "VipsImage: field {name:?} has an unexpected type"
            )));
        }
        Ok(())
    }

    pub fn get_int(&self, name: &CStr) -> Result<i64> {
        let mut i = 0;

        if unsafe { ffi::vips_image_get_int(self.raw(), name.as_ptr(), &mut i) } != 0 {
            return Err(last_error());
        }
        Ok(i.into())
    }

    pub fn get_int_default(&self, name: &CStr, def: i64) -> Result<i64> {
        if !self.has_field(name) {
            return Ok(def);
        }
        self.get_int(name)
    }

    pub fn get_int_slice(&self, name: &CStr) -> Result<Vec<i64>> {
        self.require_type(name, unsafe { ffi::vips_array_int_get_type() })?;

        let mut data = ptr::null_mut();
        let mut size = 0;

        let res = unsafe {
            ffi::vips_image_get_array_int_go(self.raw(), name.as_ptr(), &mut data, &mut size)
        };
        if res != 0 {
            return Err(last_error());
        }

        if size <= 0 || data.is_null() {
            return Ok(Vec::new());
        }

        // SAFETY: `data` points to `size` ints that belong to the image.
        let values = unsafe { slice::from_raw_parts(data, size as usize) };
        Ok(values.iter().map(|&i| i.into()).collect())
    }

    pub fn get_int_slice_default(&self, name: &CStr, def: Vec<i64>) -> Result<Vec<i64>> {
        if !self.has_field(name) {
            return Ok(def);
        }
        self.get_int_slice(name)
    }

    pub fn get_double(&self, name: &CStr) -> Result<f64> {
        let mut d = 0.0;

        if unsafe { ffi::vips_image_get_double(self.raw(), name.as_ptr(), &mut d) } != 0 {
            return Err(last_error());
        }
        Ok(d)
    }

    pub fn get_double_default(&self, name: &CStr, def: f64) -> Result<f64> {
        if !self.has_field(name) {
            return Ok(def);
        }
        self.get_double(name)
    }

    pub fn get_blob(&self, name: &CStr) -> Result<Vec<u8>> {
        self.require_type(name, unsafe { ffi::vips_blob_get_type() })?;

        let mut data = ptr::null();
        let mut size = 0;

        if unsafe { ffi::vips_image_get_blob(self.raw(), name.as_ptr(), &mut data, &mut size) } != 0
        {
            return Err(last_error());
        }
        if size > i32::MAX as usize {
            return Err(new_vips_error("blob is too large"));
        }
        if size == 0 || data.is_null() {
            return Ok(Vec::new());
        }

        // SAFETY: `data` points to `size` bytes that belong to the image.
        Ok(unsafe { slice::from_raw_parts(data.cast(), size) }.to_vec())
    }

    pub fn set_int(&mut self, name: &CStr, value: i64) {
        unsafe { ffi::vips_image_set_int(self.raw(), name.as_ptr(), value as _) }
    }

    /// # Panics
    ///
    /// If `value` is empty.
    pub fn set_int_slice(&mut self, name: &CStr, value: &[i64]) {
        assert!(!value.is_empty(), "no values to set");

        let value: Vec<c_int> = value.iter().map(|&i| i as c_int).collect();
        unsafe {
            ffi::vips_image_set_array_int_go(
                self.raw(),
                name.as_ptr(),
                value.as_ptr(),
                value.len() as _,
            );
        }
    }

    pub fn set_double(&mut self, name: &CStr, value: f64) {
        unsafe { ffi::vips_image_set_double(self.raw(), name.as_ptr(), value) }
    }

    /// Does nothing if `value` is empty.
    pub fn set_blob(&mut self, name: &CStr, value: &[u8]) {
        if value.is_empty() {
            return;
        }

        unsafe {
            ffi::vips_image_set_blob_copy(
                self.raw(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
            );
        }
    }

    pub fn cast_uchar(&mut self) -> Result<()> {
        if unsafe { ffi::vips_image_get_format(self.raw()) } == ffi::VIPS_FORMAT_UCHAR {
            return Ok(());
        }
        self.apply(|img, out| unsafe { ffi::vips_cast_go(img, out, ffi::VIPS_FORMAT_UCHAR) })
    }

    pub fn rad2float(&mut self) -> Result<()> {
        if unsafe { ffi::vips_image_get_coding(self.raw()) } != ffi::VIPS_CODING_RAD {
            return Ok(());
        }
        self.apply(|img, out| unsafe { ffi::vips_rad2float_go(img, out) })
    }

    pub fn resize(&mut self, wscale: f64, hscale: f64) -> Result<()> {
        self.apply(|img, out| unsafe { ffi::vips_resize_go(img, out, wscale, hscale) })?;

        if wscale < 1.0 || hscale < 1.0 {
            self.set_int(c"imgproxy-scaled-down", 1);
        }
        Ok(())
    }

    pub fn orientation(&self) -> i64 {
        unsafe { ffi::vips_get_orientation(self.raw()).into() }
    }

    /// Rotates by a multiple of 90 degrees and resets the orientation.
    pub fn rotate(&mut self, angle: i64) -> Result<()> {
        let vips_angle = (angle / 90) % 4;

        self.apply(|img, out| unsafe {
            let res = ffi::vips_rot_go(img, out, vips_angle as _);
            if res == 0 {
                ffi::vips_autorot_remove_angle(*out);
            }
            res
        })
    }

    pub fn flip_horizontal(&mut self) -> Result<()> {
        self.apply(|img, out| unsafe { ffi::vips_flip_horizontal_go(img, out) })
    }

    pub fn flip_vertical(&mut self) -> Result<()> {
        self.apply(|img, out| unsafe { ffi::vips_flip_vertical_go(img, out) })
    }

    pub fn flip(&mut self, horizontal: bool, vertical: bool) -> Result<()> {
        if horizontal {
            self.flip_horizontal()?;
        }
        if vertical {
            self.flip_vertical()?;
        }
        Ok(())
    }

    pub fn crop(&mut self, left: i64, top: i64, width: i64, height: i64) -> Result<()> {
        *self = self.extract(left, top, width, height)?;
        Ok(())
    }

    /// Returns an area of the image as a new image. Go stores it in an `out`
    /// argument.
    pub fn extract(&self, left: i64, top: i64, width: i64, height: i64) -> Result<Image> {
        let mut tmp = ptr::null_mut();

        let res = unsafe {
            ffi::vips_extract_area_go(
                self.raw(),
                &mut tmp,
                left as _,
                top as _,
                width as _,
                height as _,
            )
        };
        if res != 0 {
            return Err(last_error());
        }

        let mut out = Image::new();
        out.replace(tmp, Token::require()?);
        Ok(out)
    }

    pub fn smart_crop(&mut self, width: i64, height: i64) -> Result<()> {
        self.apply(|img, out| unsafe { ffi::vips_smartcrop_go(img, out, width as _, height as _) })
    }

    pub fn trim(
        &mut self,
        threshold: f64,
        smart: bool,
        color: Rgb,
        equal_hor: bool,
        equal_ver: bool,
    ) -> Result<()> {
        self.copy_memory()?;

        self.apply(|img, out| unsafe {
            ffi::vips_trim(
                img,
                out,
                threshold,
                gbool(smart),
                c_rgb(color),
                gbool(equal_hor),
                gbool(equal_ver),
            )
        })
    }

    pub fn flatten(&mut self, bg: Rgb) -> Result<()> {
        self.apply(|img, out| unsafe { ffi::vips_flatten_go(img, out, c_rgb(bg)) })
    }

    pub fn apply_filters(
        &mut self,
        blur_sigma: f64,
        sharp_sigma: f64,
        pixelate_pixels: i64,
    ) -> Result<()> {
        self.apply(|img, out| unsafe {
            ffi::vips_apply_filters(img, out, blur_sigma, sharp_sigma, pixelate_pixels as _)
        })
    }

    /// The current colourspace interpretation of the image (Go `Type`).
    pub fn interpretation(&self) -> Interpretation {
        Interpretation(unsafe { ffi::vips_image_get_interpretation(self.raw()) })
    }

    pub fn guess_interpretation(&self) -> Interpretation {
        Interpretation(unsafe { ffi::vips_image_guess_interpretation(self.raw()) })
    }

    pub fn is_rgb(&self) -> bool {
        matches!(
            self.guess_interpretation(),
            Interpretation::SRGB | Interpretation::SC_RGB | Interpretation::RGB16
        )
    }

    pub fn is_linear(&self) -> bool {
        self.guess_interpretation() == Interpretation::SC_RGB
    }

    pub fn backup_colour_profile(&mut self) {
        self.apply_or_warn("Can't backup ICC profile", |img, out| unsafe {
            ffi::vips_icc_backup(img, out)
        });
    }

    pub fn restore_colour_profile(&mut self) {
        self.apply_or_warn("Can't restore ICC profile", |img, out| unsafe {
            ffi::vips_icc_restore(img, out)
        });
    }

    /// Like the other ICC methods, only logs a failure (in Go it returns an
    /// error that is always nil).
    pub fn import_colour_profile(&mut self) {
        self.apply_or_warn("Can't import ICC profile", |img, out| unsafe {
            ffi::vips_icc_import_go(img, out)
        });
    }

    pub fn colour_profile_imported(&self) -> bool {
        self.get_int_default(c"imgproxy-icc-imported", 0)
            .is_ok_and(|imported| imported > 0)
    }

    pub fn export_colour_profile(&mut self) {
        self.apply_or_warn("Can't export ICC profile", |img, out| unsafe {
            ffi::vips_icc_export_go(img, out)
        });
    }

    pub fn transform_colour_profile_to_standard(&mut self) {
        self.apply_or_warn("Can't transform ICC profile", |img, out| unsafe {
            ffi::vips_icc_transform_standard(img, out)
        });
    }

    pub fn remove_colour_profile(&mut self) {
        self.apply_or_warn("Can't remove ICC profile", |img, out| unsafe {
            ffi::vips_icc_remove(img, out)
        });
    }

    pub fn linear_colourspace(&mut self) -> Result<()> {
        self.colorspace(Interpretation::SC_RGB)
    }

    pub fn rgb_colourspace(&mut self) -> Result<()> {
        self.colorspace(Interpretation::SRGB)
    }

    pub fn colorspace(&mut self, colorspace: Interpretation) -> Result<()> {
        if self.interpretation() == colorspace {
            return Ok(());
        }
        self.apply(|img, out| unsafe { ffi::vips_colourspace_go(img, out, colorspace.0) })
    }

    /// Computes the pixels and keeps them in memory.
    pub fn copy_memory(&mut self) -> Result<()> {
        self.apply(|img, out| unsafe {
            *out = ffi::vips_image_copy_memory(img);
            c_int::from((*out).is_null())
        })
    }

    /// Computes the pixels and returns them in their own format and bands. Go
    /// does this only in its test helpers.
    pub fn write_to_memory(&self) -> Result<Vec<u8>> {
        let mut size = 0;
        let data = unsafe { ffi::vips_image_write_to_memory(self.raw(), &mut size) };

        if data.is_null() {
            return Err(last_error());
        }

        // SAFETY: `data` points to `size` bytes that we own.
        let pixels = unsafe { slice::from_raw_parts(data.cast(), size) }.to_vec();
        unsafe { ffi::g_free(data) };
        Ok(pixels)
    }

    pub fn replicate(&mut self, width: i64, height: i64, centered: bool) -> Result<()> {
        self.apply(|img, out| unsafe {
            ffi::vips_replicate_go(img, out, width as _, height as _, gbool(centered))
        })
    }

    pub fn embed(&mut self, width: i64, height: i64, off_x: i64, off_y: i64) -> Result<()> {
        self.apply(|img, out| unsafe {
            ffi::vips_embed_go(img, out, off_x as _, off_y as _, width as _, height as _)
        })
    }

    pub fn apply_watermark(&mut self, wm: &Image, left: i64, top: i64, opacity: f64) -> Result<()> {
        self.apply(|img, out| unsafe {
            ffi::vips_apply_watermark(img, wm.raw(), out, left as _, top as _, opacity)
        })
    }

    pub fn strip(&mut self, keep_exif_copyright: bool) -> Result<()> {
        self.apply(|img, out| unsafe { ffi::vips_strip(img, out, gbool(keep_exif_copyright)) })
    }

    pub fn strip_all(&mut self) -> Result<()> {
        self.apply(|img, out| unsafe { ffi::vips_strip_all(img, out) })
    }
}

impl fmt::Debug for Image {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_none() {
            return f.write_str("Image(empty)");
        }
        f.debug_struct("Image")
            .field("width", &self.width())
            .field("height", &self.height())
            .field("bands", &self.bands())
            .finish_non_exhaustive()
    }
}
