//! Port of the Go `imagemeta/photoshop` package: the image resource blocks of
//! a Photoshop 3.0 (APP13) segment.

use std::collections::BTreeMap;

const PS3_HEADER: &[u8] = b"Photoshop 3.0\x00";
const PS3_BLOCK_HEADER: &[u8] = b"8BIM";

/// The ID of an image resource block.
pub type ResourceId = [u8; 2];

pub const IPTC_KEY: ResourceId = *b"\x04\x04";
pub const RESOLUTION_KEY: ResourceId = *b"\x03\xed";

/// Block data by resource ID. The order is fixed, while Go dumps the blocks in
/// the random order of its map.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhotoshopMap(pub BTreeMap<ResourceId, Vec<u8>>);

/// Adds the blocks of `data` to `m`. Data without the Photoshop header is
/// ignored, a truncated block ends the parsing.
///
/// # Panics
///
/// As in Go, if a block name has no terminator up to the end of the data and
/// an odd number of bytes is left.
pub fn parse(data: &[u8], m: &mut PhotoshopMap) {
    let Some(mut buf) = data.strip_prefix(PS3_HEADER) else {
        return;
    };

    // The minimal block is 12 bytes: header (4), resource ID (2), name (2),
    // size (4).
    while buf.len() >= 12 {
        let Some(block) = buf.strip_prefix(PS3_BLOCK_HEADER) else {
            buf = &buf[1..];
            continue;
        };

        let id = [block[0], block[1]];
        buf = &block[2..];

        // The name is a zero-terminated string padded to even.
        while !buf.is_empty() {
            let terminator = buf[1];
            buf = &buf[2..];
            if terminator == 0 {
                break;
            }
        }

        let Some((size, rest)) = buf.split_first_chunk() else {
            break;
        };
        let size = u32::from_be_bytes(*size) as usize;

        let Some((block_data, rest)) = rest.split_at_checked(size) else {
            break;
        };
        m.0.insert(id, block_data.to_vec());
        buf = rest;
    }
}

impl PhotoshopMap {
    /// Writes the header and every block that is not empty.
    pub fn dump(&self) -> Vec<u8> {
        let mut buf = PS3_HEADER.to_vec();

        for (id, data) in &self.0 {
            if data.is_empty() {
                continue;
            }

            buf.extend_from_slice(PS3_BLOCK_HEADER);
            buf.extend_from_slice(id);
            // Empty name.
            buf.extend_from_slice(&[0, 0]);
            buf.extend_from_slice(&(data.len() as u32).to_be_bytes());
            buf.extend_from_slice(data);
        }

        buf
    }
}

// The Go package has no tests of its own.
#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(data: &[u8]) -> PhotoshopMap {
        let mut m = PhotoshopMap::default();
        parse(data, &mut m);
        m
    }

    #[test]
    fn dump_and_parse() {
        let m = PhotoshopMap(BTreeMap::from([
            (IPTC_KEY, b"abc".to_vec()),
            (RESOLUTION_KEY, b"12345678".to_vec()),
        ]));

        let dump = m.dump();
        assert_eq!(
            dump,
            b"Photoshop 3.0\x00\
              8BIM\x03\xed\x00\x00\x00\x00\x00\x0812345678\
              8BIM\x04\x04\x00\x00\x00\x00\x00\x03abc"
        );
        assert_eq!(parsed(&dump), m);
    }

    #[test]
    fn dump_skips_empty_blocks() {
        let m = PhotoshopMap(BTreeMap::from([(IPTC_KEY, Vec::new())]));
        assert_eq!(m.dump(), PS3_HEADER);
    }

    #[test]
    fn parse_skips_garbage_and_names() {
        let m = parsed(
            b"Photoshop 3.0\x00junk\
              8BIM\x04\x04abc\x00\x00\x00\x00\x03abc\x00\
              8BIM\x03\xed\x00\x00\x00\x00\x00\x01x",
        );
        assert_eq!(m.0[&IPTC_KEY], b"abc");
        assert_eq!(m.0[&RESOLUTION_KEY], b"x");
    }

    #[test]
    fn parse_ignores_invalid_data() {
        for data in [
            &b""[..],
            b"Photoshop 3.0",
            b"Photoshop 2.5\x008BIM\x04\x04\x00\x00\x00\x00\x00\x03abc",
            // Truncated block data.
            b"Photoshop 3.0\x008BIM\x04\x04\x00\x00\x00\x00\x00\x04abc",
            // Name without a terminator.
            b"Photoshop 3.0\x008BIM\x04\x04abcdef",
        ] {
            assert_eq!(parsed(data), PhotoshopMap::default());
        }
    }

    #[test]
    #[should_panic(expected = "index out of bounds")]
    fn parse_panics_on_odd_unterminated_name() {
        parsed(b"Photoshop 3.0\x008BIM\x04\x04abcdefg");
    }
}
