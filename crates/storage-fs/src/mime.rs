//! Port of Go's `mime.TypeByExtension`. `imgproxy-httpheaders` has the same
//! table for the opposite direction, but does not export it.

use std::collections::HashMap;
use std::fs;
use std::sync::LazyLock;

const BUILTIN_TYPES: &[(&str, &str)] = &[
    (".ai", "application/postscript"),
    (".apk", "application/vnd.android.package-archive"),
    (".apng", "image/apng"),
    (".avif", "image/avif"),
    (".bin", "application/octet-stream"),
    (".bmp", "image/bmp"),
    (".com", "application/octet-stream"),
    (".css", "text/css; charset=utf-8"),
    (".csv", "text/csv; charset=utf-8"),
    (".doc", "application/msword"),
    (
        ".docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ),
    (".ehtml", "text/html; charset=utf-8"),
    (".eml", "message/rfc822"),
    (".eps", "application/postscript"),
    (".exe", "application/octet-stream"),
    (".flac", "audio/flac"),
    (".gif", "image/gif"),
    (".gz", "application/gzip"),
    (".htm", "text/html; charset=utf-8"),
    (".html", "text/html; charset=utf-8"),
    (".ico", "image/vnd.microsoft.icon"),
    (".ics", "text/calendar; charset=utf-8"),
    (".jfif", "image/jpeg"),
    (".jpeg", "image/jpeg"),
    (".jpg", "image/jpeg"),
    (".js", "text/javascript; charset=utf-8"),
    (".json", "application/json"),
    (".m4a", "audio/mp4"),
    (".mjs", "text/javascript; charset=utf-8"),
    (".mp3", "audio/mpeg"),
    (".mp4", "video/mp4"),
    (".oga", "audio/ogg"),
    (".ogg", "audio/ogg"),
    (".ogv", "video/ogg"),
    (".opus", "audio/ogg"),
    (".pdf", "application/pdf"),
    (".pjp", "image/jpeg"),
    (".pjpeg", "image/jpeg"),
    (".png", "image/png"),
    (".ppt", "application/vnd.ms-powerpoint"),
    (
        ".pptx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ),
    (".ps", "application/postscript"),
    (".rdf", "application/rdf+xml"),
    (".rtf", "application/rtf"),
    (".shtml", "text/html; charset=utf-8"),
    (".svg", "image/svg+xml"),
    (".text", "text/plain; charset=utf-8"),
    (".tif", "image/tiff"),
    (".tiff", "image/tiff"),
    (".txt", "text/plain; charset=utf-8"),
    (".vtt", "text/vtt; charset=utf-8"),
    (".wasm", "application/wasm"),
    (".wav", "audio/wav"),
    (".weba", "audio/webm"),
    (".webm", "video/webm"),
    (".webp", "image/webp"),
    (".xbl", "text/xml; charset=utf-8"),
    (".xbm", "image/x-xbitmap"),
    (".xht", "application/xhtml+xml"),
    (".xhtml", "application/xhtml+xml"),
    (".xls", "application/vnd.ms-excel"),
    (
        ".xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    (".xml", "text/xml; charset=utf-8"),
    (".xsl", "text/xml; charset=utf-8"),
    (".zip", "application/zip"),
];

const GLOBS_FILES: &[&str] = &["/usr/local/share/mime/globs2", "/usr/share/mime/globs2"];

const TYPE_FILES: &[&str] = &[
    "/etc/mime.types",
    "/etc/apache2/mime.types",
    "/etc/apache/mime.types",
    "/etc/httpd/conf/mime.types",
];

static SYSTEM_TABLE: LazyLock<Table> = LazyLock::new(Table::from_system);

/// `ext` starts with a dot. An exact match wins over a match in lower case.
pub(crate) fn type_by_extension(ext: &str) -> Option<&'static str> {
    SYSTEM_TABLE.get(ext)
}

#[derive(Default)]
struct Table {
    exact: HashMap<String, String>,
    lower: HashMap<String, String>,
}

impl Table {
    fn builtin() -> Self {
        let mut table = Self::default();
        for (ext, typ) in BUILTIN_TYPES {
            table.add(ext, typ);
        }
        table
    }

    fn from_system() -> Self {
        let mut table = Self::builtin();

        if let Some(globs) = GLOBS_FILES.iter().find_map(|path| fs::read(path).ok()) {
            table.load_globs(&String::from_utf8_lossy(&globs));
            return table;
        }

        for types in TYPE_FILES.iter().filter_map(|path| fs::read(path).ok()) {
            table.load_types(&String::from_utf8_lossy(&types));
        }
        table
    }

    fn get(&self, ext: &str) -> Option<&str> {
        self.exact
            .get(ext)
            .or_else(|| self.lower.get(&ext.to_lowercase()))
            .map(String::as_str)
    }

    /// The system files hold bare types, so a type with parameters can only
    /// come from the built-in table, where a text type always has a charset.
    fn add(&mut self, ext: &str, typ: &str) {
        let typ = if typ.starts_with("text/") && !typ.contains(';') {
            format!("{typ}; charset=utf-8")
        } else {
            typ.to_owned()
        };

        self.lower.insert(ext.to_lowercase(), typ.clone());
        self.exact.insert(ext.to_owned(), typ);
    }

    /// Reads a FreeDesktop globs2 file with `weight:mimetype:glob[:more...]`
    /// lines in weight order: the first entry of an extension wins.
    fn load_globs(&mut self, text: &str) {
        for line in text.lines().filter(|line| !line.starts_with(['#', ':'])) {
            let mut fields = line.split(':').skip(1);
            let (Some(typ), Some(glob)) = (fields.next(), fields.next()) else {
                continue;
            };

            if let Some(ext) = glob.strip_prefix('*')
                && ext.len() > 1
                && ext.starts_with('.')
                && !ext.contains(['?', '*', '['])
                && !self.exact.contains_key(ext)
            {
                self.add(ext, typ);
            }
        }
    }

    /// Reads a mime.types file with `mimetype ext ext...` lines.
    fn load_types(&mut self, text: &str) {
        for line in text.lines() {
            let mut fields = line.split_whitespace();
            let Some(typ) = fields.next().filter(|typ| !typ.starts_with('#')) else {
                continue;
            };

            for ext in fields.take_while(|ext| !ext.starts_with('#')) {
                self.add(&format!(".{ext}"), typ);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_types() {
        let table = Table::builtin();

        assert_eq!(table.get(".svg"), Some("image/svg+xml"));
        assert_eq!(table.get(".SVG"), Some("image/svg+xml"));
        assert_eq!(table.get(".css"), Some("text/css; charset=utf-8"));
        assert_eq!(table.get(".unknown"), None);
    }

    #[test]
    fn globs_file() {
        let mut table = Table::builtin();
        table.load_globs(
            "# comment\n\
             50:image/x-new:*.NEW\n\
             40:image/x-other:*.NEW\n\
             50:image/x-png:*.png\n\
             50:image/x-glob:*.a[bc]\n\
             50:text/x-new:*.txt2\n\
             broken",
        );

        assert_eq!(table.get(".NEW"), Some("image/x-new"));
        assert_eq!(table.get(".new"), Some("image/x-new"));
        assert_eq!(table.get(".png"), Some("image/png"));
        assert_eq!(table.get(".a[bc]"), None);
        assert_eq!(table.get(".txt2"), Some("text/x-new; charset=utf-8"));
    }

    #[test]
    fn types_file_overrides_builtin_types() {
        let mut table = Table::builtin();
        table.load_types("# image/x-comment\tcomment\nimage/x-new png new # old");

        assert_eq!(table.get(".png"), Some("image/x-new"));
        assert_eq!(table.get(".new"), Some("image/x-new"));
        assert_eq!(table.get(".old"), None);
        assert_eq!(table.get(".comment"), None);
    }
}
