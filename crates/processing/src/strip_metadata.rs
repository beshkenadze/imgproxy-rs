use imgproxy_base::errctx::Result;
use imgproxy_imagemeta_iptc::{self as iptc, IptcMap};
use imgproxy_imagemeta_photoshop::{self as photoshop, PhotoshopMap};
use imgproxy_vips::Image;

use crate::Processor;
use crate::pipeline::Context;
use crate::strip_xmp::strip_xmp;

/// Byline, credit and copyright notice.
const COPYRIGHT_TAGS: [u8; 3] = [80, 110, 116];

/// Returns the Photoshop metadata with only the copyright tags of its IPTC
/// data; `None` if there is nothing to keep.
pub fn strip_ps3(img: &Image) -> Option<Vec<u8>> {
    let data = img
        .get_blob(c"iptc-data")
        .ok()
        .filter(|data| !data.is_empty())?;

    let mut ps3_map = PhotoshopMap::default();
    photoshop::parse(&data, &mut ps3_map);

    let iptc_data = ps3_map.0.get(&photoshop::IPTC_KEY)?;

    let mut iptc_map = IptcMap::default();
    iptc::parse(iptc_data, &mut iptc_map).ok()?;

    iptc_map
        .0
        .retain(|key, _| key.record_id != 2 || COPYRIGHT_TAGS.contains(&key.tag_id));

    if iptc_map.0.is_empty() {
        return None;
    }

    let mut ps3_map = PhotoshopMap::default();
    ps3_map.0.insert(photoshop::IPTC_KEY, iptc_map.dump());
    Some(ps3_map.dump())
}

impl Processor {
    pub(crate) fn strip_metadata(&self, c: &mut Context<'_>) -> Result<()> {
        if !c.po.strip_metadata() {
            return Ok(());
        }

        let keep_copyright = c.po.keep_copyright();

        let (mut ps3_data, mut xmp_data) = (None, None);

        if keep_copyright {
            ps3_data = strip_ps3(c.img);
            xmp_data = c
                .img
                .get_blob(c"xmp-data")
                .ok()
                .and_then(|data| strip_xmp(&data));
        }

        c.img.strip(keep_copyright)?;

        if let Some(data) = ps3_data {
            c.img.set_blob(c"iptc-data", &data);
        }

        if let Some(data) = xmp_data {
            c.img.set_blob(c"xmp-data", &data);
        }

        Ok(())
    }
}
