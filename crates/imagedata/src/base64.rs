//! Go `base64.StdEncoding.DecodeString`. The `base64` crate is stricter: it
//! rejects line breaks and non-zero trailing bits. Its messages differ too.

use imgproxy_base::errctx::{Error, Result};

fn corrupt_input(offset: usize) -> Error {
    Error::text(format!("illegal base64 data at input byte {offset}"))
}

fn sextet(c: u8) -> Option<u32> {
    let value = match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    };
    Some(value.into())
}

pub(crate) fn decode(src: &[u8]) -> Result<Vec<u8>> {
    let skip_newlines = |mut pos: usize| {
        while matches!(src.get(pos), Some(b'\r' | b'\n')) {
            pos += 1;
        }
        pos
    };

    let mut out = Vec::with_capacity(src.len() / 4 * 3);
    let mut pos = 0;

    loop {
        let mut quantum = 0;

        for j in 0..4 {
            pos = skip_newlines(pos);
            let Some(&c) = src.get(pos) else {
                return if j == 0 {
                    Ok(out)
                } else {
                    Err(corrupt_input(pos - j))
                };
            };
            pos += 1;

            if let Some(value) = sextet(c) {
                quantum |= value << (18 - 6 * j);
                continue;
            }

            if c != b'=' || j < 2 {
                return Err(corrupt_input(pos - 1));
            }
            if j == 2 {
                pos = skip_newlines(pos);
                match src.get(pos) {
                    None => return Err(corrupt_input(src.len())),
                    Some(b'=') => pos += 1,
                    Some(_) => return Err(corrupt_input(pos - 1)),
                }
            }
            pos = skip_newlines(pos);
            if pos < src.len() {
                return Err(corrupt_input(pos));
            }

            out.extend_from_slice(&quantum.to_be_bytes()[1..j]);
            return Ok(out);
        }

        out.extend_from_slice(&quantum.to_be_bytes()[1..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_like_go() {
        for (src, expected) in [
            ("", &b""[..]),
            ("Zm9v", b"foo"),
            ("Zm9vYg==", b"foob"),
            ("Zm9vYmE=", b"fooba"),
            ("Zm\r\n9vYg=\n=\n", b"foob"),
            // Non-zero trailing bits.
            ("Zm9vYh==", b"foob"),
            ("+/+/", b"\xfb\xff\xbf"),
        ] {
            assert_eq!(decode(src.as_bytes()).unwrap(), expected, "{src:?}");
        }
    }

    /// The offsets are the output of Go.
    #[test]
    fn errors_like_go() {
        for (src, offset) in [
            ("!!!!", 0),
            ("====", 0),
            ("x===", 1),
            ("=AAA", 0),
            ("A=AA", 1),
            ("AA=A", 2),
            ("AA==A", 4),
            ("AAA=AAAA", 4),
            ("AAAAA", 4),
            ("AAAAAA", 4),
            ("A=", 1),
            ("A==", 1),
            ("AA=", 3),
            ("AAAAAA=", 7),
            ("AA=\n", 4),
            ("AA\n", 1),
            ("AAA=\nA", 5),
            ("invalid-base64-data!!!", 7),
        ] {
            assert_eq!(
                decode(src.as_bytes()).unwrap_err().to_string(),
                format!("illegal base64 data at input byte {offset}"),
                "{src:?}"
            );
        }
    }
}
