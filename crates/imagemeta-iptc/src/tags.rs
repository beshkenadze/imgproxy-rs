use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use imgproxy_base::errctx::Result;
use serde_json::Value;

use crate::errors::iptc_error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagFormat {
    Byte,
    Short,
    Long,
    String,
    Binary,
    Date,
    Time,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TagKey {
    pub record_id: u8,
    pub tag_id: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagInfo {
    pub name: &'static str,
    pub title: &'static str,
    pub format: TagFormat,
    pub required: bool,
    pub repeatable: bool,
    pub min_size: i64,
    pub max_size: i64,
}

#[allow(clippy::too_many_arguments)]
const fn tag(
    record_id: u8,
    tag_id: u8,
    name: &'static str,
    title: &'static str,
    format: TagFormat,
    required: bool,
    repeatable: bool,
    min_size: i64,
    max_size: i64,
) -> (TagKey, TagInfo) {
    (
        TagKey { record_id, tag_id },
        TagInfo {
            name,
            title,
            format,
            required,
            repeatable,
            min_size,
            max_size,
        },
    )
}

/// Sorted by key. Arguments: record ID, tag ID, name, title, format, required,
/// repeatable, minimal and maximal size.
#[rustfmt::skip]
static TAGS: [(TagKey, TagInfo); 77] = [
    tag(1, 0, "ModelVersion", "Model Version", TagFormat::Short, true, false, 2, 2),
    tag(1, 5, "Destination", "Destination", TagFormat::String, false, true, 0, 1024),
    tag(1, 20, "FileFormat", "File Format", TagFormat::Short, true, false, 2, 2),
    tag(1, 22, "FileVersion", "File Version", TagFormat::Short, true, false, 2, 2),
    tag(1, 30, "ServiceID", "Service Identifier", TagFormat::String, true, false, 0, 10),
    tag(1, 40, "EnvelopeNum", "Envelope Number", TagFormat::String, true, false, 8, 8),
    tag(1, 50, "ProductID", "Product I.D.", TagFormat::String, false, true, 0, 32),
    tag(1, 60, "EnvelopePriority", "Envelope Priority", TagFormat::String, false, false, 1, 1),
    tag(1, 70, "DateSent", "Date Sent", TagFormat::Date, true, false, 8, 8),
    tag(1, 80, "TimeSent", "Time Sent", TagFormat::Time, false, false, 11, 11),
    tag(1, 90, "CharacterSet", "Coded Character Set", TagFormat::Binary, false, false, 0, 32),
    tag(1, 100, "UNO", "Unique Name of Object", TagFormat::String, false, false, 14, 80),
    tag(1, 120, "ARMID", "ARM Identifier", TagFormat::Short, false, false, 2, 2),
    tag(1, 122, "ARMVersion", "ARM Version", TagFormat::Short, false, false, 2, 2),
    tag(2, 0, "RecordVersion", "Record Version", TagFormat::Short, true, false, 2, 2),
    tag(2, 3, "ObjectType", "Object Type Reference", TagFormat::String, false, false, 3, 67),
    tag(2, 4, "ObjectAttribute", "Object Attribute Reference", TagFormat::String, false, true, 4, 68),
    tag(2, 5, "ObjectName", "Object Name", TagFormat::String, false, false, 0, 64),
    tag(2, 7, "EditStatus", "Edit Status", TagFormat::String, false, false, 0, 64),
    tag(2, 8, "EditorialUpdate", "Editorial Update", TagFormat::String, false, false, 2, 2),
    tag(2, 10, "Urgency", "Urgency", TagFormat::String, false, false, 1, 1),
    tag(2, 12, "SubjectRef", "Subject Reference", TagFormat::String, false, true, 13, 236),
    tag(2, 15, "Category", "Category", TagFormat::String, false, false, 0, 3),
    tag(2, 20, "SupplCategory", "Supplemental Category", TagFormat::String, false, true, 0, 32),
    tag(2, 22, "FixtureID", "Fixture Identifier", TagFormat::String, false, false, 0, 32),
    tag(2, 25, "Keywords", "Keywords", TagFormat::String, false, true, 0, 64),
    tag(2, 26, "ContentLocCode", "Content Location Code", TagFormat::String, false, true, 3, 3),
    tag(2, 27, "ContentLocName", "Content Location Name", TagFormat::String, false, true, 0, 64),
    tag(2, 30, "ReleaseDate", "Release Date", TagFormat::Date, false, false, 8, 8),
    tag(2, 35, "ReleaseTime", "Release Time", TagFormat::Time, false, false, 11, 11),
    tag(2, 37, "ExpirationDate", "Expiration Date", TagFormat::Date, false, false, 8, 8),
    tag(2, 38, "ExpirationTime", "Expiration Time", TagFormat::Time, false, false, 11, 11),
    tag(2, 40, "SpecialInstructions", "Special Instructions", TagFormat::String, false, false, 0, 256),
    tag(2, 42, "ActionAdvised", "Action Advised", TagFormat::String, false, false, 2, 2),
    tag(2, 45, "RefService", "Reference Service", TagFormat::String, false, true, 0, 10),
    tag(2, 47, "RefDate", "Reference Date", TagFormat::Date, false, true, 8, 8),
    tag(2, 50, "RefNumber", "Reference Number", TagFormat::String, false, true, 8, 8),
    tag(2, 55, "DateCreated", "Date Created", TagFormat::Date, false, false, 8, 19),
    tag(2, 60, "TimeCreated", "Time Created", TagFormat::Time, false, false, 6, 11),
    tag(2, 62, "DigitalCreationDate", "Digital Creation Date", TagFormat::Date, false, false, 8, 8),
    tag(2, 63, "DigitalCreationTime", "Digital Creation Time", TagFormat::Time, false, false, 11, 11),
    tag(2, 65, "OriginatingProgram", "Originating Program", TagFormat::String, false, false, 0, 32),
    tag(2, 70, "ProgramVersion", "Program Version", TagFormat::String, false, false, 0, 10),
    tag(2, 75, "ObjectCycle", "Object Cycle", TagFormat::String, false, false, 1, 1),
    tag(2, 80, "Byline", "By-line", TagFormat::String, false, true, 0, 32),
    tag(2, 85, "BylineTitle", "By-line Title", TagFormat::String, false, true, 0, 32),
    tag(2, 90, "City", "City", TagFormat::String, false, false, 0, 32),
    tag(2, 92, "Sublocation", "Sub-location", TagFormat::String, false, false, 0, 32),
    tag(2, 95, "State", "Province/State", TagFormat::String, false, false, 0, 32),
    tag(2, 100, "CountryCode", "Country Code", TagFormat::String, false, false, 3, 3),
    tag(2, 101, "CountryName", "Country Name", TagFormat::String, false, false, 0, 64),
    tag(2, 103, "OrigTransRef", "Original Transmission Reference", TagFormat::String, false, false, 0, 32),
    tag(2, 105, "Headline", "Headline", TagFormat::String, false, false, 0, 256),
    tag(2, 110, "Credit", "Credit", TagFormat::String, false, false, 0, 32),
    tag(2, 115, "Source", "Source", TagFormat::String, false, false, 0, 32),
    tag(2, 116, "CopyrightNotice", "Copyright Notice", TagFormat::String, false, false, 0, 128),
    tag(2, 118, "Contact", "Contact", TagFormat::String, false, true, 0, 128),
    tag(2, 120, "Caption", "Caption/Abstract", TagFormat::String, false, false, 0, 2000),
    tag(2, 122, "WriterEditor", "Writer/Editor", TagFormat::String, false, true, 0, 32),
    tag(2, 125, "RasterizedCaption", "Rasterized Caption", TagFormat::Binary, false, false, 7360, 7360),
    tag(2, 130, "ImageType", "Image Type", TagFormat::String, false, false, 2, 2),
    tag(2, 131, "ImageOrientation", "Image Orientation", TagFormat::String, false, false, 1, 1),
    tag(2, 135, "LanguageID", "Language Identifier", TagFormat::String, false, false, 2, 3),
    tag(2, 150, "AudioType", "Audio Type", TagFormat::String, false, false, 2, 2),
    tag(2, 151, "AudioSamplingRate", "Audio Sampling Rate", TagFormat::String, false, false, 6, 6),
    tag(2, 152, "AudioSamplingRes", "Audio Sampling Resolution", TagFormat::String, false, false, 2, 2),
    tag(2, 153, "AudioDuration", "Audio Duration", TagFormat::String, false, false, 6, 6),
    tag(2, 154, "AudioOutcue", "Audio Outcue", TagFormat::String, false, false, 0, 64),
    tag(2, 200, "PreviewFileFormat", "Preview File Format", TagFormat::Short, false, false, 2, 2),
    tag(2, 201, "PreviewFileFormatVer", "Preview File Format Version", TagFormat::Short, false, false, 2, 2),
    tag(2, 202, "PreviewData", "Preview Data", TagFormat::Binary, false, false, 0, 256000),
    tag(7, 10, "SizeMode", "Size Mode", TagFormat::Byte, true, false, 1, 1),
    tag(7, 20, "MaxSubfileSize", "Max Subfile Size", TagFormat::Long, true, false, 3, 4),
    tag(7, 90, "ObjectSizeAnnounced", "Object Size Announced", TagFormat::Long, false, false, 3, 4),
    tag(7, 95, "MaxObjectSize", "Maximum Object Size", TagFormat::Long, false, false, 3, 4),
    tag(8, 10, "Subfile", "Subfile", TagFormat::Binary, true, true, 0, u32::MAX as i64),
    tag(9, 10, "ConfirmedDataSize", "Confirmed Data Size", TagFormat::Long, true, false, 3, 4),
];

pub(crate) fn find_tag_info(key: TagKey) -> Option<&'static TagInfo> {
    TAGS.binary_search_by_key(&key, |(key, _)| *key)
        .ok()
        .map(|i| &TAGS[i].1)
}

pub fn get_tag_info(key: TagKey) -> Result<&'static TagInfo> {
    find_tag_info(key)
        .ok_or_else(|| iptc_error(format!("unknown tag {}:{}", key.record_id, key.tag_id)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagValue {
    pub format: TagFormat,
    pub raw: Vec<u8>,
}

impl TagValue {
    /// The big-endian number in the first 4 bytes, or in all of them if there
    /// are fewer.
    pub fn int(&self) -> i64 {
        self.raw
            .iter()
            .take(4)
            .fold(0, |n, b| n << 8 | i64::from(*b))
    }

    /// Go `MarshalJSON` (and `Typecast`): a number, base64 or a string.
    pub fn to_json(&self) -> Value {
        match self.format {
            TagFormat::Byte | TagFormat::Short | TagFormat::Long => self.int().into(),
            TagFormat::Binary => BASE64.encode(&self.raw).into(),
            TagFormat::String | TagFormat::Date | TagFormat::Time => go_json_string(&self.raw),
        }
    }
}

/// Go replaces every invalid byte with U+FFFD, `from_utf8_lossy` every invalid
/// sequence.
fn go_json_string(raw: &[u8]) -> Value {
    let mut s = String::with_capacity(raw.len());
    for chunk in raw.utf8_chunks() {
        s.push_str(chunk.valid());
        s.extend(chunk.invalid().iter().map(|_| char::REPLACEMENT_CHARACTER));
    }
    s.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_sorted() {
        assert!(TAGS.is_sorted_by(|(a, _), (b, _)| a < b));
    }

    #[test]
    fn tag_info() {
        let info = get_tag_info(TagKey {
            record_id: 2,
            tag_id: 80,
        })
        .unwrap();
        assert_eq!(info.name, "Byline");
        assert!(info.repeatable);

        let err = get_tag_info(TagKey {
            record_id: 3,
            tag_id: 1,
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "unknown tag 3:1");
        assert_eq!(err.status_code(), 422);
        assert_eq!(err.public_message(), "Invalid IPTC data");
        assert!(!err.should_report());
    }

    #[test]
    fn int() {
        let int = |raw: &[u8]| {
            let raw = raw.to_vec();
            TagValue {
                format: TagFormat::Long,
                raw,
            }
            .int()
        };

        assert_eq!(int(&[]), 0);
        assert_eq!(int(&[0xFF]), 0xFF);
        assert_eq!(int(&[1, 2]), 0x0102);
        assert_eq!(int(&[1, 2, 3]), 0x010203);
        assert_eq!(int(&[0xFF, 2, 3, 4]), 0xFF020304);
        assert_eq!(int(&[1, 2, 3, 4, 5]), 0x01020304);
    }
}
