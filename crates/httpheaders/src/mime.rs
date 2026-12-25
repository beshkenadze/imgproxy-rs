//! The part of Go's standard `mime` package behind `mime.ExtensionsByType`:
//! the built-in table plus the MIME database of the system.

use std::collections::{BTreeSet, HashMap, HashSet};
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

/// Returns the first extension in alphabetical order, with the leading dot
/// (Go `ExtensionsByType(typ)[0]`).
pub(crate) fn first_extension_by_type(typ: &str) -> Option<&'static str> {
    SYSTEM_TABLE.first_extension(typ)
}

struct Table {
    extensions: HashMap<String, BTreeSet<String>>,
    known: HashSet<String>,
}

impl Table {
    fn builtin() -> Self {
        let mut table = Self {
            extensions: HashMap::new(),
            known: HashSet::new(),
        };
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

    fn first_extension(&self, typ: &str) -> Option<&str> {
        let extensions = self.extensions.get(&parse_media_type(typ)?)?;
        extensions.first().map(String::as_str)
    }

    fn add(&mut self, ext: &str, typ: &str) {
        let Some(typ) = parse_media_type(typ) else {
            return;
        };

        self.known.insert(ext.to_owned());
        self.extensions
            .entry(typ)
            .or_default()
            .insert(ext.to_lowercase());
    }

    /// Reads a FreeDesktop globs2 file with `weight:mimetype:glob[:more...]`
    /// lines in weight order: the first entry of an extension wins.
    fn load_globs(&mut self, text: &str) {
        for line in text.lines() {
            let mut fields = line.split(':');
            let (Some(weight), Some(typ), Some(glob)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };

            let Some(ext) = glob.strip_prefix('*') else {
                continue;
            };
            if weight.is_empty()
                || weight.starts_with('#')
                || ext.len() < 2
                || !ext.starts_with('.')
                || ext.contains(['?', '*', '['])
                || self.known.contains(ext)
            {
                continue;
            }

            self.add(ext, typ);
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

/// Go `ParseMediaType`, without the parameters in the result. Returns `None`
/// where Go returns an error, which includes invalid parameters.
fn parse_media_type(v: &str) -> Option<String> {
    let (base, mut rest) = v.split_at(v.find(';').unwrap_or(v.len()));
    let media_type = base.to_lowercase().trim().to_owned();
    check_media_type(&media_type)?;

    let mut params = HashMap::new();

    loop {
        rest = rest.trim_start();
        if rest.is_empty() || rest.trim_end() == ";" {
            return Some(media_type);
        }

        let (key, value, tail) = consume_media_param(rest)?;
        if params.get(&key).is_some_and(|known| *known != value) {
            return None;
        }
        params.insert(key, value);
        rest = tail;
    }
}

fn check_media_type(s: &str) -> Option<()> {
    let (_, rest) = consume_token(s)?;
    if rest.is_empty() {
        return Some(());
    }

    let (_, rest) = consume_token(rest.strip_prefix('/')?)?;
    rest.is_empty().then_some(())
}

fn consume_media_param(v: &str) -> Option<(String, Vec<u8>, &str)> {
    let rest = v.strip_prefix(';')?.trim_start();
    let (key, rest) = consume_token(rest)?;
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    let (value, rest) = consume_value(rest)?;

    Some((key.to_lowercase(), value, rest))
}

fn consume_token(v: &str) -> Option<(&str, &str)> {
    let is_token_char = |c: char| c.is_ascii_graphic() && !is_special(c);
    let end = v.find(|c| !is_token_char(c)).unwrap_or(v.len());

    (end > 0).then(|| v.split_at(end))
}

fn is_special(c: char) -> bool {
    "()<>@,;:\\\"/[]?=".contains(c)
}

/// Consumes a token or a quoted string.
fn consume_value(v: &str) -> Option<(Vec<u8>, &str)> {
    if !v.starts_with('"') {
        return consume_token(v).map(|(token, rest)| (token.into(), rest));
    }

    let bytes = v.as_bytes();
    let mut value = Vec::new();
    let mut i = 1;

    while let Some(&c) = bytes.get(i) {
        match c {
            b'"' => return Some((value, &v[i + 1..])),
            b'\r' | b'\n' => return None,
            // Any other backslash is a literal one: MSIE sends unescaped paths.
            b'\\' if bytes.get(i + 1).is_some_and(|&c| is_special(c.into())) => {
                i += 1;
                value.push(bytes[i]);
            }
            _ => value.push(c),
        }
        i += 1;
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_table() {
        let table = Table::builtin();

        for (typ, expected) in [
            ("image/png", Some(".png")),
            ("IMAGE/PNG; q=1", Some(".png")),
            ("image/jpeg", Some(".jfif")),
            ("text/html", Some(".ehtml")),
            ("image/unknown", None),
            ("image/", None),
            ("", None),
        ] {
            assert_eq!(table.first_extension(typ), expected, "{typ}");
        }
    }

    #[test]
    fn globs_file() {
        let mut table = Table::builtin();
        table.load_globs(
            "# comment\n\
             50:image/x-new:*.NEW\n\
             50:image/x-other:*.NEW\n\
             50:image/x-png:*.png\n\
             50:image/x-glob:*.a[bc]\n\
             50:image/x-short:*.\n\
             50:text/x-readme:readme*\n\
             :image/x-weight:*.weight\n\
             broken",
        );

        assert_eq!(table.first_extension("image/x-new"), Some(".new"));
        for typ in [
            "image/x-other",
            "image/x-png",
            "image/x-glob",
            "image/x-short",
            "text/x-readme",
            "image/x-weight",
        ] {
            assert_eq!(table.first_extension(typ), None, "{typ}");
        }
    }

    #[test]
    fn types_file() {
        let mut table = Table::builtin();
        table.load_types(
            "# image/x-comment\tcomment\n\
             image/x-new\tnew2 new1 # new0\n\
             image/x-empty\n\
             image/jpeg jpeg jpg jpe\n\
             application/x-png png",
        );

        assert_eq!(table.first_extension("image/x-new"), Some(".new1"));
        assert_eq!(table.first_extension("image/x-comment"), None);
        assert_eq!(table.first_extension("image/x-empty"), None);
        assert_eq!(table.first_extension("image/jpeg"), Some(".jfif"));
        assert_eq!(table.first_extension("application/x-png"), Some(".png"));
        assert_eq!(table.first_extension("image/png"), Some(".png"));
    }

    #[test]
    fn media_types() {
        for (v, expected) in [
            ("Image/PNG", Some("image/png")),
            (" image/png ; charset=utf-8", Some("image/png")),
            ("image/png;", Some("image/png")),
            ("image/png; a=\"b;c\\\"d\"; e=f", Some("image/png")),
            ("image/png; a=b; a=b", Some("image/png")),
            ("image/png; a=b; a=c", None),
            ("image/png; a", None),
            ("image/png; a=", None),
            ("image/png; a=\"b", None),
            ("form-data", Some("form-data")),
            ("image/png/x", None),
            ("im age/png", None),
            ("/png", None),
        ] {
            assert_eq!(parse_media_type(v).as_deref(), expected, "{v}");
        }
    }
}
