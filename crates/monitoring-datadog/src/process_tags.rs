use std::path::Path;

const MAX_LEN: usize = 200;

/// The tags that describe the process, such as `entrypoint.name:imgproxy`.
pub(crate) fn collect() -> String {
    let exe = std::env::current_exe().ok();
    let workdir = std::env::current_dir().ok();
    join(exe.as_deref(), workdir.as_deref())
}

fn join(exe: Option<&Path>, workdir: Option<&Path>) -> String {
    let mut tags = Vec::new();
    let mut add = |key: &str, value: &str| tags.push(normalize(&format!("{key}:{value}")));

    if let Some(exe) = exe {
        if let Some(dir) = exe.parent().and_then(dir_name) {
            add("entrypoint.basedir", &dir);
        }
        add(
            "entrypoint.name",
            &exe.file_name().unwrap_or_default().to_string_lossy(),
        );
        add("entrypoint.type", "executable");
    }
    if let Some(dir) = workdir.and_then(dir_name) {
        add("entrypoint.workdir", &dir);
    }
    add("svc.user", "true");

    tags.join(",")
}

fn dir_name(dir: &Path) -> Option<String> {
    let name = dir.file_name()?.to_string_lossy();
    (name != "bin").then(|| name.into_owned())
}

/// Lowercases the letters and replaces what a tag cannot have with `_`.
fn normalize(tag: &str) -> String {
    let mut out = String::new();
    let mut chars = 0;
    // Underscores are written only before another character.
    let mut replaced = false;

    for (i, c) in tag.char_indices() {
        let lower = c.to_lowercase().next().unwrap_or(c);
        let c = if lower.len_utf8() == c.len_utf8() {
            lower
        } else {
            c
        };
        let valid = c.is_alphabetic() || c == ':';
        // A tag starts with a letter.
        if valid || chars > 0 {
            chars += 1;
            if valid || c.is_numeric() || matches!(c, '.' | '/' | '-') {
                if std::mem::take(&mut replaced) {
                    out.push('_');
                }
                out.push(c);
            } else {
                replaced = true;
            }
        }
        if i + c.len_utf8() >= 2 * MAX_LEN || chars >= MAX_LEN {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects() {
        assert_eq!(
            join(
                Some(Path::new("/opt/My App/imgproxy")),
                Some(Path::new("/srv/images"))
            ),
            "entrypoint.basedir:my_app,entrypoint.name:imgproxy,\
             entrypoint.type:executable,entrypoint.workdir:images,svc.user:true"
        );
        assert_eq!(
            join(Some(Path::new("/usr/bin/imgproxy")), Some(Path::new("/"))),
            "entrypoint.name:imgproxy,entrypoint.type:executable,svc.user:true"
        );
        assert_eq!(join(None, None), "svc.user:true");
    }

    #[test]
    fn normalizes() {
        for (tag, want) in [
            ("a:B-1./", "a:b-1./"),
            ("1a", "a"),
            ("a  _b", "a_b"),
            ("a:b__", "a:b"),
            ("É\u{1f363}x", "é_x"),
        ] {
            assert_eq!(normalize(tag), want);
        }
        assert_eq!(normalize(&"a".repeat(300)).len(), 200);
        assert_eq!(normalize(&format!("a{}", "\u{1f363}".repeat(300))), "a");
    }
}
