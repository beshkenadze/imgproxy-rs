use std::mem::swap;

use imgproxy_base::errctx::Result;

use crate::Processor;
use crate::pipeline::Context;

impl Processor {
    pub(crate) fn scale(&self, c: &mut Context<'_>) -> Result<()> {
        if c.wscale == 1.0 && c.hscale == 1.0 {
            return Ok(());
        }

        let (mut wscale, mut hscale) = (c.wscale, c.hscale);

        if (c.angle + c.po.rotate()) % 180 == 90 {
            swap(&mut wscale, &mut hscale);
        }

        let colorspace = c.img.interpretation();

        if self.config.use_linear_colorspace {
            // We need this to keep colors consistent after processing.
            c.img.import_colour_profile();
            c.img.linear_colourspace()?;
        }

        c.img.resize(wscale, hscale)?;

        if self.config.use_linear_colorspace {
            c.img.colorspace(colorspace)?;
        }

        Ok(())
    }
}
