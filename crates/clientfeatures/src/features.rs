/// "Prefer" applies when the resulting format is unknown, "enforce" even if
/// the resulting format is set.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Features {
    pub prefer_webp: bool,
    pub enforce_webp: bool,

    pub prefer_avif: bool,
    pub enforce_avif: bool,

    pub prefer_jxl: bool,
    pub enforce_jxl: bool,

    /// 0 if the client sent no valid hint.
    pub client_hints_width: i64,
    /// 0 if the client sent no valid hint.
    pub client_hints_dpr: f64,
}
