use imgproxy_base::errctx::Result;
use imgproxy_imagedata::ImageData;
use imgproxy_vips::Image;

/// Go `Image.Load`. Keep a clone of `data` until the pixels of `img` are
/// computed: the readers fail once the last clone is gone.
pub(crate) fn load(
    img: &mut Image,
    data: &ImageData,
    shrink: f64,
    page: i64,
    pages: i64,
) -> Result<()> {
    img.load(data.reader(), data.format(), shrink, page, pages)
}

/// Go `Image.LoadThumbnail`; see [`load`].
pub(crate) fn load_thumbnail(img: &mut Image, data: &ImageData) -> Result<()> {
    img.load_thumbnail(data.reader(), data.format())
}
