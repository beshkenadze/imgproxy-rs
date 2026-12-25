//! Port of the Go `imagemeta/iptc` package.

mod errors;
mod tags;

use std::collections::BTreeMap;

use imgproxy_base::errctx::Result;
use serde_json::Value;

pub use errors::IptcError;
pub use tags::{TagFormat, TagInfo, TagKey, TagValue, get_tag_info};

use errors::iptc_error;
use tags::find_tag_info;

const TAG_HEADER: u8 = 0x1c;

/// Tag values by key. The order is fixed, while Go dumps the tags in the
/// random order of its map.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IptcMap(pub BTreeMap<TagKey, Vec<TagValue>>);

/// Adds the tags of `data` to `m`. Unknown tags and tags with a wrong size are
/// skipped. After an error `m` keeps the tags that go before it.
pub fn parse(data: &[u8], m: &mut IptcMap) -> Result<()> {
    let mut buf = data;

    // The minimal tag is 5 bytes: header, record ID, tag ID and size (2).
    while let [header, record_id, tag_id, size_hi, size_lo, rest @ ..] = buf {
        if *header != TAG_HEADER {
            buf = &buf[1..];
            continue;
        }
        buf = rest;

        let size = match u16::from_be_bytes([*size_hi, *size_lo]) {
            size @ ..0x8000 => u64::from(size),
            // The size of the extended size.
            0x8004 => u64::from(u32::from_be_bytes(read_size(&mut buf)?)),
            0x8008 => u64::from_be_bytes(read_size(&mut buf)?),
            _ => return Err(iptc_error("invalid IPTC data size")),
        };

        let Some((tag_data, rest)) = usize::try_from(size)
            .ok()
            .and_then(|size| buf.split_at_checked(size))
        else {
            return Err(iptc_error(format!(
                "invalid IPTC data size: {size} exceeds remaining {} bytes",
                buf.len()
            )));
        };
        buf = rest;

        let key = TagKey {
            record_id: *record_id,
            tag_id: *tag_id,
        };
        // An invalid tag is just not added.
        let _ = m.add_tag(key, tag_data);
    }

    Ok(())
}

fn read_size<const N: usize>(buf: &mut &[u8]) -> Result<[u8; N]> {
    let Some((size, rest)) = buf.split_first_chunk() else {
        // The messages of Go's `io.EOF` and `io.ErrUnexpectedEOF`.
        let err = if buf.is_empty() {
            "EOF"
        } else {
            "unexpected EOF"
        };
        return Err(iptc_error(format!("invalid IPTC data size: {err}")));
    };
    *buf = rest;
    Ok(*size)
}

impl IptcMap {
    /// Adds a value of a repeatable tag, replaces the value of any other tag.
    pub fn add_tag(&mut self, key: TagKey, data: &[u8]) -> Result<()> {
        let info = get_tag_info(key)?;

        let size = data.len() as i64;
        if size < info.min_size || size > info.max_size {
            return Err(iptc_error(format!(
                "invalid tag data size. Min: {}, Max: {}, Has: {size}",
                info.min_size, info.max_size
            )));
        }

        let values = self.0.entry(key).or_default();
        if !info.repeatable {
            values.clear();
        }
        values.push(TagValue {
            format: info.format,
            raw: data.to_vec(),
        });

        Ok(())
    }

    pub fn dump(&self) -> Vec<u8> {
        let mut buf = Vec::new();

        for (key, values) in &self.0 {
            for value in values {
                // A bigger value does not fit into the format.
                let Ok(size) = u32::try_from(value.raw.len()) else {
                    continue;
                };

                buf.extend_from_slice(&[TAG_HEADER, key.record_id, key.tag_id]);
                match u16::try_from(size) {
                    Ok(size @ ..0x8000) => buf.extend_from_slice(&size.to_be_bytes()),
                    _ => {
                        buf.extend_from_slice(&0x8004_u16.to_be_bytes());
                        buf.extend_from_slice(&size.to_be_bytes());
                    }
                }
                buf.extend_from_slice(&value.raw);
            }
        }

        buf
    }

    /// Go `MarshalJSON`: the values by tag title.
    pub fn to_json(&self) -> Value {
        let mut json = serde_json::Map::new();

        for (key, values) in &self.0 {
            let Some(info) = find_tag_info(*key) else {
                continue;
            };

            let value = if info.repeatable {
                values.iter().map(TagValue::to_json).collect()
            } else {
                values[0].to_json()
            };

            // Additional fields for backward compatibility.
            match (key.record_id, key.tag_id) {
                (2, 5) => json.insert("Name".to_owned(), value.clone()),
                (2, 120) => json.insert("Caption".to_owned(), value.clone()),
                _ => None,
            };
            json.insert(info.title.to_owned(), value);
        }

        json.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BYLINE: TagKey = TagKey {
        record_id: 2,
        tag_id: 80,
    };

    #[test]
    fn parse_datasets() {
        let tests: [(&str, &[u8], &[&str]); 3] = [
            ("short dataset", b"\x1c\x02\x50\x00\x03abc", &["abc"]),
            (
                "four-byte size followed by another dataset",
                b"\x1c\x02\x50\x80\x04\x00\x00\x00\x03abc\x1c\x02\x50\x00\x03def",
                &["abc", "def"],
            ),
            (
                "eight-byte size followed by another dataset",
                b"\x1c\x02\x50\x80\x08\x00\x00\x00\x00\x00\x00\x00\x03abc\x1c\x02\x50\x00\x03def",
                &["abc", "def"],
            ),
        ];

        for (name, data, want) in tests {
            let mut m = IptcMap::default();
            parse(data, &mut m).unwrap();
            let got: Vec<_> = m.0[&BYLINE].iter().map(|v| &v.raw[..]).collect();
            let want: Vec<_> = want.iter().map(|v| v.as_bytes()).collect();
            assert_eq!(got, want, "{name}");
        }
    }

    #[test]
    fn parse_errors() {
        let tests: [(&str, &[u8], &str); 7] = [
            (
                "oversized short size",
                b"\x1c\x02\x50\x00\x0aabc",
                ": 10 exceeds remaining 3 bytes",
            ),
            (
                "oversized four-byte size",
                b"\x1c\x02\x50\x80\x04\xff\xff\xff\xff\x00\x00\x00\x00",
                ": 4294967295 exceeds remaining 4 bytes",
            ),
            (
                "oversized eight-byte size",
                b"\x1c\x02\x50\x80\x08\x80\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00",
                ": 9223372036854775808 exceeds remaining 4 bytes",
            ),
            (
                "truncated four-byte size",
                b"\x1c\x02\x50\x80\x04\x00\x00\x00",
                ": unexpected EOF",
            ),
            (
                "truncated eight-byte size",
                b"\x1c\x02\x50\x80\x08\x00\x00\x00\x00\x00\x00\x00",
                ": unexpected EOF",
            ),
            ("missing size", b"\x1c\x02\x50\x80\x04", ": EOF"),
            ("unknown size of size", b"\x1c\x02\x50\x80\x05abcde", ""),
        ];

        for (name, data, want) in tests {
            let err = parse(data, &mut IptcMap::default()).unwrap_err();
            assert!(err.is::<IptcError>(), "{name}");
            assert_eq!(
                err.to_string(),
                format!("invalid IPTC data size{want}"),
                "{name}"
            );
        }
    }

    #[test]
    fn parse_skips_garbage_and_invalid_tags() {
        let mut m = IptcMap::default();
        // An unknown tag, an urgency of a wrong size, two urgencies.
        parse(
            b"junk\x1c\x03\x01\x00\x01a\x1c\x02\x0a\x00\x0212\
              \x1c\x02\x0a\x00\x015\x1c\x02\x0a\x00\x016",
            &mut m,
        )
        .unwrap();

        assert_eq!(m.dump(), b"\x1c\x02\x0a\x00\x016");
    }

    #[test]
    fn dump_extended_size() {
        let preview = TagKey {
            record_id: 2,
            tag_id: 202,
        };

        for (len, header) in [
            (0x7FFF, &b"\x1c\x02\xca\x7f\xff"[..]),
            (0x8000, b"\x1c\x02\xca\x80\x04\x00\x00\x80\x00"),
            (0x10000, b"\x1c\x02\xca\x80\x04\x00\x01\x00\x00"),
        ] {
            let mut m = IptcMap::default();
            m.add_tag(preview, &vec![7; len]).unwrap();

            let dump = m.dump();
            assert!(dump.starts_with(header));
            assert_eq!(dump.len(), header.len() + len);

            let mut parsed = IptcMap::default();
            parse(&dump, &mut parsed).unwrap();
            assert_eq!(parsed, m);
        }
    }

    /// The expected value is the output of the Go code.
    #[test]
    fn to_json() {
        let mut m = IptcMap::default();
        parse(
            b"\x1c\x01\x00\x00\x02\x00\x04\x1c\x01\x5a\x00\x03\x1b%G\
              \x1c\x02\x05\x00\x04name\x1c\x02\x78\x00\x05a\xe2\x82<b\
              \x1c\x02\x50\x00\x03abc\x1c\x02\x50\x00\x03def\x1c\x07\x14\x00\x03\x01\x02\x03",
            &mut m,
        )
        .unwrap();

        let want = include_str!("../testdata/marshal.json");
        assert_eq!(m.to_json(), serde_json::from_str::<Value>(want).unwrap());
    }
}
