//! Decoders for the non-UTF-8 encodings an XML declaration can name: the
//! equivalent of Go's `charset.NewReaderLabel`.
//!
//! The decoders are ports of the ones in `golang.org/x/text/encoding`, and
//! the tables are dumped from the same package. A WHATWG decoder is not a
//! drop-in replacement: x/text splits malformed input into U+FFFD differently.

mod labels;

/// Little-endian `u16` rows of 128 entries for the bytes 0x80..=0xFF.
static SINGLE_BYTE: &[u8] = include_bytes!("charset/single_byte.bin");
static GBK: &[u8] = include_bytes!("charset/gbk.bin");
/// Pairs of little-endian `u16`: the first linear index of a range and its
/// first code point.
static GB18030_RANGES: &[u8] = include_bytes!("charset/gb18030.bin");
/// The only table with code points outside of the BMP: little-endian `u32`.
static BIG5: &[u8] = include_bytes!("charset/big5.bin");
static JIS0208: &[u8] = include_bytes!("charset/jis0208.bin");
static JIS0212: &[u8] = include_bytes!("charset/jis0212.bin");
static EUC_KR: &[u8] = include_bytes!("charset/euckr.bin");

const INVALID: u32 = 0xFFFD;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Charset {
    Utf8,
    /// The row number in [`SINGLE_BYTE`].
    SingleByte(usize),
    Gbk,
    Gb18030,
    Big5,
    EucJp,
    Iso2022Jp,
    ShiftJis,
    EucKr,
    Replacement,
    Utf16Be,
    Utf16Le,
}

impl Charset {
    pub(crate) fn for_label(label: &[u8]) -> Option<Self> {
        let label = String::from_utf8_lossy(label);
        // Go lowercases rune by rune, so only the first char of a multi-char
        // mapping counts.
        let label: String = label
            .trim()
            .chars()
            .filter_map(|c| c.to_lowercase().next())
            .collect();

        labels::LABELS
            .iter()
            .find(|(name, _)| *name == label)
            .map(|(_, charset)| *charset)
    }
}

#[derive(Debug, Clone, Copy)]
enum JpState {
    Ascii,
    Katakana,
    Jis0208,
    Jis0212,
}

/// A streaming decoder: keeps the incomplete tail of the input until the next
/// call.
pub(crate) struct Decoder {
    charset: Charset,
    jp_state: JpState,
    pending: Vec<u8>,
}

impl Decoder {
    pub(crate) fn new(charset: Charset) -> Self {
        Self {
            charset,
            jp_state: JpState::Ascii,
            pending: Vec::new(),
        }
    }

    /// Decodes the next piece of input to UTF-8.
    pub(crate) fn decode(&mut self, input: &[u8], at_eof: bool) -> Vec<u8> {
        self.pending.extend_from_slice(input);

        let mut out = Vec::with_capacity(self.pending.len());
        let consumed = self.transform(at_eof, &mut out);
        // Not `drain`: a document can have many idle decoders, and the tail
        // is a few bytes at most.
        self.pending = self.pending[consumed..].to_vec();

        out
    }

    fn transform(&mut self, at_eof: bool, out: &mut Vec<u8>) -> usize {
        let src = self.pending.as_slice();
        let jp_state = &mut self.jp_state;

        match self.charset {
            Charset::Utf8 => decode_utf8(src, at_eof, out),
            Charset::Replacement => {
                if at_eof {
                    push(out, INVALID);
                }
                src.len()
            }
            Charset::SingleByte(row) => decode_with(src, out, |src, out| {
                push(out, single_byte(row, src[0]));
                Some(1)
            }),
            Charset::Big5 => decode_with(src, out, |src, out| big5(src, at_eof, out)),
            Charset::Gbk => decode_runes(src, out, |src| gbk(src, at_eof, false)),
            Charset::Gb18030 => decode_runes(src, out, |src| gbk(src, at_eof, true)),
            Charset::EucJp => decode_runes(src, out, |src| euc_jp(src, at_eof)),
            Charset::ShiftJis => decode_runes(src, out, |src| shift_jis(src, at_eof)),
            Charset::EucKr => decode_runes(src, out, |src| euc_kr(src, at_eof)),
            Charset::Utf16Be => {
                decode_runes(src, out, |src| utf16(src, at_eof, u16::from_be_bytes))
            }
            Charset::Utf16Le => {
                decode_runes(src, out, |src| utf16(src, at_eof, u16::from_le_bytes))
            }
            Charset::Iso2022Jp => {
                decode_with(src, out, |src, out| iso2022_jp(src, at_eof, jp_state, out))
            }
        }
    }
}

/// A decoded code point and the number of bytes it takes, or `None` if more
/// input is necessary.
type Rune = Option<(u32, usize)>;

/// Calls `step` on the rest of `src` until it asks for more input. `step`
/// writes its output itself and returns the number of consumed bytes.
fn decode_with(
    src: &[u8],
    out: &mut Vec<u8>,
    mut step: impl FnMut(&[u8], &mut Vec<u8>) -> Option<usize>,
) -> usize {
    let mut pos = 0;
    while pos < src.len() {
        let Some(size) = step(&src[pos..], out) else {
            break;
        };
        pos += size;
    }
    pos
}

fn decode_runes(src: &[u8], out: &mut Vec<u8>, mut step: impl FnMut(&[u8]) -> Rune) -> usize {
    decode_with(src, out, |src, out| {
        let (rune, size) = step(src)?;
        push(out, rune);
        Some(size)
    })
}

fn push(out: &mut Vec<u8>, rune: u32) {
    let c = char::from_u32(rune).unwrap_or(char::REPLACEMENT_CHARACTER);
    out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
}

fn table_u16(table: &[u8], index: usize) -> Option<u32> {
    let entry = table.get(index * 2..index * 2 + 2)?;
    Some(u32::from(u16::from_le_bytes([entry[0], entry[1]])))
}

/// Looks up a code point; holes of the table are zeros.
fn lookup(table: &[u8], index: usize) -> u32 {
    table_u16(table, index)
        .filter(|&rune| rune != 0)
        .unwrap_or(INVALID)
}

/// The result for a sequence that the input cuts short.
fn short(at_eof: bool) -> Rune {
    at_eof.then_some((INVALID, 1))
}

fn single_byte(row: usize, byte: u8) -> u32 {
    if byte < 0x80 {
        return u32::from(byte);
    }
    lookup(SINGLE_BYTE, row * 128 + usize::from(byte - 0x80))
}

fn decode_utf8(src: &[u8], at_eof: bool, out: &mut Vec<u8>) -> usize {
    let mut pos = 0;
    for chunk in src.utf8_chunks() {
        out.extend_from_slice(chunk.valid().as_bytes());
        pos += chunk.valid().len();

        let invalid = chunk.invalid();
        if invalid.is_empty() {
            continue;
        }
        if !at_eof && pos + invalid.len() == src.len() {
            break;
        }
        push(out, INVALID);
        pos += invalid.len();
    }
    pos
}

fn utf16(src: &[u8], at_eof: bool, to_unit: fn([u8; 2]) -> u16) -> Rune {
    let unit = |at: usize| Some(u32::from(to_unit([*src.get(at)?, *src.get(at + 1)?])));

    let Some(first) = unit(0) else {
        return short(at_eof);
    };
    if !(0xD800..=0xDFFF).contains(&first) {
        return Some((first, 2));
    }

    match unit(2) {
        Some(second @ 0xDC00..=0xDFFF) => {
            // A low surrogate consumes the low surrogate after it too.
            let rune = if first < 0xDC00 {
                ((first - 0xD800) << 10) + (second - 0xDC00) + 0x10000
            } else {
                INVALID
            };
            Some((rune, 4))
        }
        Some(_) => Some((INVALID, 2)),
        None => at_eof.then_some((INVALID, 2)),
    }
}

fn gbk(src: &[u8], at_eof: bool, gb18030: bool) -> Rune {
    let c0 = src[0];
    match c0 {
        0..0x80 => return Some((u32::from(c0), 1)),
        0x80 => return Some((0x20AC, 1)),
        0xFF => return Some((INVALID, 1)),
        _ => {}
    }

    let Some(&c1) = src.get(1) else {
        return short(at_eof);
    };
    let c1 = match c1 {
        0x40..=0x7E => c1 - 0x40,
        0x80..=0xFE => c1 - 0x41,
        0x30..0x40 if gb18030 => return gb18030_four_bytes(src, at_eof),
        _ => return Some((INVALID, 1)),
    };

    let index = usize::from(c0 - 0x81) * 190 + usize::from(c1);
    Some((lookup(GBK, index), 2))
}

fn gb18030_four_bytes(src: &[u8], at_eof: bool) -> Rune {
    let &[c0, c1, c2, c3, ..] = src else {
        return short(at_eof);
    };
    if !(0x81..=0xFE).contains(&c2) || !(0x30..0x3A).contains(&c3) {
        return Some((INVALID, 1));
    }

    let linear = ((u32::from(c0 - 0x81) * 10 + u32::from(c1 - 0x30)) * 126 + u32::from(c2 - 0x81))
        * 10
        + u32::from(c3 - 0x30);

    if linear < 39420 {
        let (first, rune) = GB18030_RANGES
            .chunks_exact(4)
            .map(|range| {
                (
                    u32::from(u16::from_le_bytes([range[0], range[1]])),
                    u32::from(u16::from_le_bytes([range[2], range[3]])),
                )
            })
            .take_while(|&(first, _)| linear >= first)
            .last()
            .unwrap_or_default();
        return Some((linear - first + rune, 4));
    }

    match linear.checked_sub(189_000) {
        Some(offset @ 0..0x100000) => Some((offset + 0x10000, 4)),
        _ => Some((INVALID, 1)),
    }
}

fn big5(src: &[u8], at_eof: bool, out: &mut Vec<u8>) -> Option<usize> {
    let c0 = src[0];
    let (rune, size) = match (c0, src.get(1)) {
        (0..0x80, _) => (u32::from(c0), 1),
        (0x80 | 0xFF, _) => (INVALID, 1),
        (_, None) => short(at_eof)?,
        (_, Some(0..0x40)) => (INVALID, 1),
        (_, Some(0x7F..=0xA0 | 0xFF)) => (INVALID, 2),
        (_, Some(&c1)) => {
            let c1 = if c1 < 0x7F { c1 - 0x40 } else { c1 - 0x62 };
            let index = usize::from(c0 - 0x81) * 157 + usize::from(c1);
            // Two code points each, so they are not in the table.
            let pair = match index {
                1133 => "\u{00CA}\u{0304}",
                1135 => "\u{00CA}\u{030C}",
                1164 => "\u{00EA}\u{0304}",
                1166 => "\u{00EA}\u{030C}",
                _ => "",
            };
            if !pair.is_empty() {
                out.extend_from_slice(pair.as_bytes());
                return Some(2);
            }

            let rune = BIG5
                .get(index * 4..index * 4 + 4)
                .map(|entry| u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]))
                .filter(|&rune| rune != 0)
                .unwrap_or(INVALID);
            (rune, 2)
        }
    };

    push(out, rune);
    Some(size)
}

fn euc_kr(src: &[u8], at_eof: bool) -> Rune {
    let c0 = src[0];
    match c0 {
        0..0x80 => return Some((u32::from(c0), 1)),
        0x80 | 0xFF => return Some((INVALID, 1)),
        _ => {}
    }

    let Some(&c1) = src.get(1) else {
        return short(at_eof);
    };
    let index = if c0 < 0xC7 {
        let column = match c1 {
            0x41..0x5B => Some(c1 - 0x41),
            0x61..0x7B => Some(c1 - 0x61 + 26),
            0x81..=0xFE => Some(c1 - 0x81 + 52),
            _ => None,
        };
        column.map(|column| 178 * usize::from(c0 - 0x81) + usize::from(column))
    } else if (0xA1..=0xFE).contains(&c1) {
        Some(178 * (0xC7 - 0x81) + usize::from(c0 - 0xC7) * 94 + usize::from(c1 - 0xA1))
    } else {
        None
    };

    match index.map_or(INVALID, |index| lookup(EUC_KR, index)) {
        INVALID if c1 < 0x80 => Some((INVALID, 1)),
        rune => Some((rune, 2)),
    }
}

fn shift_jis(src: &[u8], at_eof: bool) -> Rune {
    let c0 = src[0];
    let row = match c0 {
        0..=0x80 => return Some((u32::from(c0), 1)),
        0xA1..=0xDF => return Some((u32::from(c0) + (0xFF61 - 0xA1), 1)),
        0x81..=0x9F => 2 * (c0 - 0x70) - 0x21,
        0xE0..=0xFC => 2 * (c0 - 0xB0) - 0x21,
        _ => return Some((INVALID, 1)),
    };

    let Some(&c1) = src.get(1) else {
        return short(at_eof);
    };
    let (row, column) = match c1 {
        0..0x40 | 0x7F => return Some((INVALID, 1)),
        0x40..=0x7E => (row - 1, c1 - 0x40),
        0x80..=0x9E => (row - 1, c1 - 0x41),
        0x9F..=0xFC => (row, c1 - 0x9F),
        _ => return Some((INVALID, 2)),
    };

    let index = usize::from(row) * 94 + usize::from(column);
    Some((lookup(JIS0208, index), 2))
}

fn euc_jp(src: &[u8], at_eof: bool) -> Rune {
    let c0 = src[0];
    match c0 {
        0..0x80 => Some((u32::from(c0), 1)),

        0x8E => match src.get(1) {
            None => short(at_eof),
            Some(0..0xA1 | 0xFF) => Some((INVALID, 1)),
            Some(&c1 @ 0xA1..=0xDF) => Some((u32::from(c1) + (0xFF61 - 0xA1), 2)),
            Some(_) => Some((INVALID, 2)),
        },

        0x8F => {
            let &[_, c1, c2, ..] = src else {
                let size = match src.get(1) {
                    Some(0xA1..=0xFD) => 2,
                    _ => 1,
                };
                return at_eof.then_some((INVALID, size));
            };
            if !(0xA1..=0xFE).contains(&c1) {
                return Some((INVALID, 1));
            }
            if !(0xA1..=0xFE).contains(&c2) {
                return Some((INVALID, 2));
            }
            let index = usize::from(c1 - 0xA1) * 94 + usize::from(c2 - 0xA1);
            Some((lookup(JIS0212, index), 3))
        }

        0xA1..=0xFE => match src.get(1) {
            None => short(at_eof),
            Some(&c1 @ 0xA1..=0xFE) => {
                let index = usize::from(c0 - 0xA1) * 94 + usize::from(c1 - 0xA1);
                Some((lookup(JIS0208, index), 2))
            }
            Some(_) => Some((INVALID, 1)),
        },

        _ => Some((INVALID, 1)),
    }
}

fn iso2022_jp(src: &[u8], at_eof: bool, state: &mut JpState, out: &mut Vec<u8>) -> Option<usize> {
    const ESC: u8 = 0x1B;

    let c0 = src[0];
    let (rune, size) = match (c0, *state) {
        (0x80.., _) => (INVALID, 1),

        (ESC, _) => {
            let (next, size) = match src {
                [_, b'$', b'@' | b'B', ..] => (JpState::Jis0208, 3),
                [_, b'$', b'(', b'D', ..] => (JpState::Jis0212, 4),
                [_, b'(', b'B' | b'J', ..] => (JpState::Ascii, 3),
                [_, b'(', b'I', ..] => (JpState::Katakana, 3),
                [_] | [_, _] | [_, b'$', b'('] if !at_eof => return None,
                _ => {
                    push(out, INVALID);
                    return Some(1);
                }
            };
            *state = next;
            return Some(size);
        }

        (_, JpState::Ascii) => (u32::from(c0), 1),

        (0x21..0x60, JpState::Katakana) => (u32::from(c0) + (0xFF61 - 0x21), 1),
        (_, JpState::Katakana) => (INVALID, 1),

        (b'\n', _) => {
            *state = JpState::Ascii;
            (u32::from(c0), 1)
        }

        (_, JpState::Jis0208 | JpState::Jis0212) => match src.get(1) {
            None => short(at_eof)?,
            Some(&c1) => {
                let table = match *state {
                    JpState::Jis0208 => JIS0208,
                    _ => JIS0212,
                };
                // Go does not check that the bytes are in 0x21..0x7F: the
                // subtraction wraps and the index can hit another row.
                let index =
                    usize::from(c0.wrapping_sub(0x21)) * 94 + usize::from(c1.wrapping_sub(0x21));
                (lookup(table, index), 2)
            }
        },
    };

    push(out, rune);
    Some(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hashes of the x/text output for [`input`].
    const GO_HASHES: [(&str, u64); 40] = [
        ("utf-8", 0x167b_9754_1407_f6ef),
        ("ibm866", 0x7eb4_9e92_1446_04ab),
        ("iso-8859-2", 0xa0b4_2917_4bdb_d7b6),
        ("iso-8859-3", 0xd698_dd41_e97f_025e),
        ("iso-8859-4", 0xe166_8541_fe15_bd26),
        ("iso-8859-5", 0xa672_4ec6_a34c_0dcb),
        ("iso-8859-6", 0xc1e3_b88c_4859_925b),
        ("iso-8859-7", 0x2f60_6095_2f30_5198),
        ("iso-8859-8", 0xc0d9_c53c_5e27_6afb),
        ("iso-8859-8-i", 0xc0d9_c53c_5e27_6afb),
        ("iso-8859-10", 0x1af1_c022_9fb5_53ce),
        ("iso-8859-13", 0xc87d_2538_7511_9f07),
        ("iso-8859-14", 0x3971_352f_0fc4_823f),
        ("iso-8859-15", 0x41f1_f789_6944_0e8d),
        ("iso-8859-16", 0x1778_7acf_033a_50d8),
        ("koi8-r", 0x4427_8f10_e306_5ad5),
        ("koi8-u", 0x5f37_6818_d541_662d),
        ("macintosh", 0x35eb_1012_61a1_dbf8),
        ("windows-874", 0x0a83_99fb_5c59_d08b),
        ("windows-1250", 0xf7e0_20f7_c754_572d),
        ("windows-1251", 0x0ef0_228f_04d9_63fc),
        ("windows-1252", 0xdc28_9a40_c3b7_afef),
        ("windows-1253", 0x4aca_2dfe_206c_665f),
        ("windows-1254", 0x949c_3251_79b4_e7df),
        ("windows-1255", 0x2396_60eb_5bd1_6db3),
        ("windows-1256", 0xf284_07b8_6b00_97e7),
        ("windows-1257", 0x8a7c_f30a_71eb_2da4),
        ("windows-1258", 0x4eb6_f756_d8f6_a04f),
        ("x-mac-cyrillic", 0xb6d2_b50c_5b0d_6dfe),
        ("gbk", 0xe41f_f854_4158_51ac),
        ("gb18030", 0x9c97_fde6_f81e_d1cb),
        ("big5", 0xb815_d701_e327_8c1c),
        ("euc-jp", 0x3bcc_f9b1_3bd5_3679),
        ("iso-2022-jp", 0x78a5_742d_3c5c_c076),
        ("shift_jis", 0x5b6a_e0ca_51ba_c56a),
        ("euc-kr", 0xa352_f4bc_9317_4e75),
        ("replacement", 0x6f6d_661b_9658_624a),
        ("utf-16be", 0xbc8c_5a09_ca68_c81c),
        ("utf-16le", 0x76fe_800c_d929_2e8a),
        ("x-user-defined", 0x46cb_d149_4f4b_50c3),
    ];

    /// All pairs of bytes in every ISO-2022-JP state, with three- and
    /// four-byte sequences in the first one.
    fn input() -> Vec<u8> {
        let mut data = Vec::new();
        for escape in ["", "\x1B$B", "\x1B$(D", "\x1B(I"] {
            for a in 0..=0xFF {
                for b in 0..=0xFF {
                    // For every pair: a newline or an escape sequence among
                    // the pairs switches to another state.
                    data.extend_from_slice(escape.as_bytes());
                    data.extend_from_slice(&[a, b, b'.']);
                    if escape.is_empty() {
                        data.extend_from_slice(&[0x8F, a, b, b'.']);
                        data.extend_from_slice(&[0x81 + a % 0x7E, 0x30 + a % 10]);
                        data.extend_from_slice(&[0x81 + b % 0x7E, 0x30 + b % 10]);
                    }
                }
            }
        }
        data.extend_from_slice(&[0x8F, 0xA1]);
        data
    }

    #[test]
    fn decodes_like_go() {
        let input = input();

        for (label, expected) in GO_HASHES {
            let mut decoder = Decoder::new(Charset::for_label(label.as_bytes()).unwrap());
            let mut hash = 0xCBF2_9CE4_8422_2325_u64;
            let mut add = |out: Vec<u8>| {
                for b in out {
                    hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3);
                }
            };

            // The odd size splits the sequences at every position.
            for piece in input.chunks(4093) {
                add(decoder.decode(piece, false));
            }
            add(decoder.decode(&[], true));

            assert_eq!(hash, expected, "{label}");
        }
    }

    #[test]
    fn labels_ignore_case_and_surrounding_spaces() {
        assert_eq!(Charset::for_label(b" GBK\t"), Some(Charset::Gbk));
        assert_eq!(
            Charset::for_label("\u{212A}OI8-R".as_bytes()),
            Charset::for_label(b"koi8-r")
        );
        assert_eq!(Charset::for_label(b"utf-32le"), None);
        assert_eq!(Charset::for_label(b""), None);
    }
}
