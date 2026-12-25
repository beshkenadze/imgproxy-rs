use std::sync::Arc;

use imgproxy_auximageprovider::Provider;
use imgproxy_base::errctx::Result;
use imgproxy_processing_svg as svg;
use imgproxy_security::Checker;
use imgproxy_vips as vips;

use crate::Config;

/// Processes images according to its configuration.
pub struct Processor {
    pub(crate) config: Config,
    pub(crate) security_checker: Arc<Checker>,
    pub(crate) watermark_provider: Option<Arc<dyn Provider>>,
    pub(crate) svg: svg::Processor,
}

impl Processor {
    /// Go `processing.New`. libvips must be running, see [`Config::validate`].
    pub fn new(
        mut config: Config,
        security_checker: Arc<Checker>,
        watermark: Option<Arc<dyn Provider>>,
    ) -> Result<Self> {
        config.validate()?;
        config
            .preferred_formats
            .retain(|&format| vips::supports_save(format));

        Ok(Self {
            svg: svg::Processor::new(config.svg.clone()),
            config,
            security_checker,
            watermark_provider: watermark,
        })
    }
}
