//! Port of the decrypting part of `amazon-s3-encryption-client-go` v4, as
//! `storage.go` configures it: any KMS key, no legacy algorithms.

use std::collections::HashMap;
use std::io;
use std::pin::Pin;
use std::task::{Poll, ready};

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::hkdf::{HKDF_SHA512, KeyType, Salt};
use aws_sdk_s3::operation::get_object::GetObjectOutput;
use aws_smithy_types::Blob;
use base64::prelude::BASE64_STANDARD;
use base64::{DecodeError, Engine};
use imgproxy_storage::Body;
use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};

use crate::error::{CallError, DECRYPT, GET_OBJECT};

type Result<T, E = CallError> = std::result::Result<T, E>;

const INSTRUCTION_FILE_SUFFIX: &str = ".instruction";

const COMMIT_KEY_ALGORITHM: &str = "115";
const COMMIT_KEY_ALGORITHM_ID: [u8; 2] = [0x00, 0x73];
const COMMIT_KEY_LEN: usize = 28;
const MESSAGE_ID_LEN: usize = 28;
const DATA_KEY_LEN: usize = 32;
const GCM_ALGORITHM: &str = "AES/GCM/NoPadding";
const CBC_ALGORITHM: &str = "AES/CBC/PKCS5Padding";
const CTR_ALGORITHM: &str = "AES/CTR/NoPadding";

const KMS_CONTEXT_WRAPPING: &str = "kms+context";
const KMS_ALGORITHM_KEY: &str = "aws:x-amz-cek-alg";

pub(crate) struct Decryptor {
    kms: aws_sdk_kms::Client,
    /// Go loads an instruction file with a client that it makes from the default
    /// AWS config, not from the config of the storage.
    instructions: aws_sdk_s3::Client,
}

/// The metadata by the names of the headers without the `x-amz-meta-` prefix.
struct Metadata(HashMap<String, String>);

impl Metadata {
    fn get(&self, name: &str) -> &str {
        self.0.get(name).map(String::as_str).unwrap_or_default()
    }

    /// The V3 value, or the V2 one if it is empty.
    fn either(&self, v3: &str, v2: &str) -> &str {
        match self.get(v3) {
            "" => self.get(v2),
            value => value,
        }
    }

    fn decode(&self, v3: &str, v2: &str, what: &str) -> Result<Vec<u8>> {
        BASE64_STANDARD.decode(self.either(v3, v2)).map_err(|err| {
            let offset = match err {
                DecodeError::InvalidByte(offset, _)
                | DecodeError::InvalidLastSymbol { offset, .. } => offset,
                DecodeError::InvalidLength(len) => len,
                DecodeError::InvalidPadding => self.either(v3, v2).len(),
            };
            CallError::text(format!(
                "unable to get decoded {what}: illegal base64 data at input byte {offset}"
            ))
        })
    }

    fn wrapping_algorithm(&self) -> Result<&str> {
        match (self.get("x-amz-w"), self.get("x-amz-wrap-alg")) {
            ("", "") => Err(CallError::text("no wrapping algorithm found in metadata")),
            ("", algorithm) => Ok(algorithm),
            ("02", _) => Ok("AES/GCM"),
            ("12", _) => Ok(KMS_CONTEXT_WRAPPING),
            ("22", _) => Ok("RSA-OAEP-SHA1"),
            (algorithm, _) => Err(CallError::text(format!(
                "unknown V3 wrapping algorithm: {algorithm}"
            ))),
        }
    }
}

impl Decryptor {
    pub(crate) fn new(kms: aws_sdk_kms::Client, instructions: aws_sdk_s3::Client) -> Self {
        Self { kms, instructions }
    }

    /// Finds the key of the object. The body is decrypted when it is read.
    pub(crate) async fn decrypt(
        &self,
        bucket: &str,
        key: &str,
        object: &mut GetObjectOutput,
    ) -> Result<Body> {
        self.try_decrypt(bucket, key, object)
            .await
            .map_err(|err| err.with_prefix(&format!("operation error {}, ", GET_OBJECT.name)))
    }

    async fn try_decrypt(
        &self,
        bucket: &str,
        key: &str,
        object: &mut GetObjectOutput,
    ) -> Result<Body> {
        let headers = object.metadata().cloned().unwrap_or_default();
        let metadata = self
            .load_metadata(bucket, key, headers)
            .await
            .map_err(|err| {
                err.with_prefix(&format!(
                    "failed to load objectMetadata: bucket={bucket}; key={key}; err="
                ))
            })?;

        let algorithm = metadata.either("x-amz-c", "x-amz-cek-alg");
        let is_committing = match algorithm {
            COMMIT_KEY_ALGORITHM => true,
            GCM_ALGORITHM => false,
            "" => {
                return Err(CallError::text(
                    "no content encryption algorithm found in metadata",
                ));
            }
            CBC_ALGORITHM => {
                return Err(CallError::text(format!(
                    "configure client with enable legacy unauthenticated modes set to true \
                     to decrypt with {}",
                    metadata.get("x-amz-cek-alg")
                )));
            }
            CTR_ALGORITHM => {
                return Err(CallError::text(format!(
                    "invalid content encryption algorithm found in metadata: {}",
                    metadata.get("x-amz-cek-alg")
                )));
            }
            _ => {
                return Err(CallError::text(format!(
                    "invalid content encryption algorithm found in metadata: {algorithm}"
                )));
            }
        };

        let context = if is_committing {
            match metadata.wrapping_algorithm().unwrap_or_default() {
                KMS_CONTEXT_WRAPPING => metadata.get("x-amz-t"),
                "AES/GCM" | "RSA-OAEP-SHA1" => metadata.get("x-amz-m"),
                other => {
                    return Err(CallError::text(format!(
                        "error while getting material description for committing algorithm: \
                         unsupported wrapping algorithm for getting Material Description: {other}"
                    )));
                }
            }
        } else {
            metadata.get("x-amz-matdesc")
        };
        let context = if is_committing && context.is_empty() {
            "{}"
        } else {
            context
        };

        let encrypted_key = metadata.decode("x-amz-3", "x-amz-key-v2", "key for materials")?;
        let iv = metadata.decode("x-amz-i", "x-amz-iv", "IV for materials")?;
        let wrapping = metadata
            .wrapping_algorithm()
            .map_err(|err| err.with_prefix("unable to get wrapping algorithm for materials: "))?;
        let context = decode_double_encoding(context);
        let commitment = if is_committing {
            metadata.decode(
                "x-amz-d",
                "x-amz-d",
                "key commitment for committing algorithm",
            )?
        } else {
            Vec::new()
        };

        let data_key = self
            .decrypt_key(encrypted_key, &context, wrapping, algorithm)
            .await
            .map_err(|err| err.with_prefix("error while decrypting materials: "))?;

        let cipher = if is_committing {
            Cipher::committing(&data_key, &iv, &commitment)?
        } else {
            Cipher::plain(&data_key, &iv)?
        };

        let body = std::mem::take(&mut object.body);
        Ok(Box::new(DecryptedBody::new(async move {
            let mut data = Vec::new();
            body.into_async_read().read_to_end(&mut data).await?;
            cipher.open(data)
        })))
    }

    async fn load_metadata(
        &self,
        bucket: &str,
        key: &str,
        headers: HashMap<String, String>,
    ) -> Result<Metadata> {
        let has = |name: &str| headers.contains_key(name);

        let exclusive_keys = ["x-amz-key", "x-amz-key-v2", "x-amz-3"];
        if exclusive_keys.iter().filter(|key| has(key)).count() > 1 {
            return Err(CallError::text(
                "invalid metadata format: metadata contains conflicting exclusive mapkeys",
            ));
        }

        if has("x-amz-iv") && has("x-amz-key") {
            return Err(CallError::text(
                "api error V1NotSupportedError: The AWS SDK for Go does not support version 1",
            ));
        }

        let is_v2 = has("x-amz-iv") && has("x-amz-key-v2");
        let is_v3 = has("x-amz-3") && has("x-amz-d") && has("x-amz-i");
        if is_v2 || is_v3 {
            // The other version must not fill the gaps.
            const V2: [&str; 5] = [
                "x-amz-key-v2",
                "x-amz-iv",
                "x-amz-matdesc",
                "x-amz-wrap-alg",
                "x-amz-cek-alg",
            ];

            let mut headers = headers;
            headers.retain(|name, _| V2.contains(&name.as_str()) == is_v2);
            return Ok(Metadata(headers));
        }

        let mut metadata = self.load_instructions(bucket, key).await?;
        if !metadata.get("x-amz-3").is_empty() {
            let from_headers = ["x-amz-c", "x-amz-d", "x-amz-i"];
            if from_headers
                .iter()
                .any(|name| !metadata.get(name).is_empty())
            {
                return Err(CallError::text(
                    "invalid metadata format: missing V3 header values in instruction file format",
                ));
            }

            for name in from_headers {
                let value = headers.get(name).cloned().unwrap_or_default();
                metadata.0.insert(name.to_owned(), value);
            }
        }

        Ok(metadata)
    }

    async fn load_instructions(&self, bucket: &str, key: &str) -> Result<Metadata> {
        let object = self
            .instructions
            .get_object()
            .bucket(bucket)
            .key(format!("{key}{INSTRUCTION_FILE_SUFFIX}"))
            .send()
            .await
            .map_err(|err| CallError::from_sdk(&GET_OBJECT, err, attempts(&self.instructions)))?;

        let data = object
            .body
            .collect()
            .await
            .map_err(|err| CallError::text(err.to_string()))?;
        let values: Map<String, Value> = serde_json::from_slice(&data.into_bytes())
            .map_err(|err| CallError::text(err.to_string()))?;

        parse_instructions(values)
    }

    async fn decrypt_key(
        &self,
        encrypted_key: Vec<u8>,
        context: &str,
        wrapping: &str,
        algorithm: &str,
    ) -> Result<Vec<u8>> {
        let context: HashMap<String, String> =
            serde_json::from_str(context).map_err(|err| CallError::text(err.to_string()))?;

        if wrapping != KMS_CONTEXT_WRAPPING {
            return Err(CallError::text(format!(
                "x-amz-cek-alg value `{wrapping}` did not match an expected algorithm"
            )));
        }

        match context.get(KMS_ALGORITHM_KEY) {
            None => {
                return Err(CallError::text(format!(
                    "required key {KMS_ALGORITHM_KEY} is missing from encryption context"
                )));
            }
            Some(value) if value != algorithm => {
                return Err(CallError::text(
                    "the content encryption algorithm used at encryption time does not match \
                     the algorithm stored for decryption time. The object may be altered or corrupted",
                ));
            }
            _ => {}
        }

        let out = self
            .kms
            .decrypt()
            .set_encryption_context(Some(context))
            .ciphertext_blob(Blob::new(encrypted_key))
            .send()
            .await
            .map_err(|err| {
                let retries = self.kms.config().retry_config();
                CallError::from_sdk(&DECRYPT, err, retries.map_or(3, |r| r.max_attempts()))
            })?;

        Ok(out.plaintext.map(Blob::into_inner).unwrap_or_default())
    }
}

pub(crate) fn attempts(client: &aws_sdk_s3::Client) -> u32 {
    let retries = client.config().retry_config();
    retries.map_or(3, |retries| retries.max_attempts())
}

struct Cipher {
    key: LessSafeKey,
    nonce: [u8; NONCE_LEN],
    aad: &'static [u8],
}

impl Cipher {
    fn plain(key: &[u8], iv: &[u8]) -> Result<Self> {
        let nonce = iv.try_into().map_err(|_| {
            CallError::text(format!(
                "invalid nonce length: expected {NONCE_LEN} bytes, got {} bytes for algorithm \
                 {GCM_ALGORITHM}",
                iv.len()
            ))
        })?;

        Self::new(key, nonce, &[])
    }

    fn new(key: &[u8], nonce: [u8; NONCE_LEN], aad: &'static [u8]) -> Result<Self> {
        // Go also takes 16 and 24 bytes, but only for keys that no client writes.
        let key = UnboundKey::new(&AES_256_GCM, key)
            .map_err(|_| CallError::text(format!("crypto/aes: invalid key size {}", key.len())))?;

        Ok(Self {
            key: LessSafeKey::new(key),
            nonce,
            aad,
        })
    }

    /// Checks the key commitment and derives the key of the content.
    fn committing(data_key: &[u8], message_id: &[u8], commitment: &[u8]) -> Result<Self> {
        if data_key.len() != DATA_KEY_LEN {
            return Err(CallError::text(format!(
                "plaintext data key length must be {DATA_KEY_LEN} bytes, got {}",
                data_key.len()
            )));
        }
        if message_id.len() != MESSAGE_ID_LEN {
            return Err(CallError::text(format!(
                "message ID length must be {MESSAGE_ID_LEN} bytes, got {}",
                message_id.len()
            )));
        }

        let derive = |label: &[u8], out: &mut [u8]| {
            Salt::new(HKDF_SHA512, message_id)
                .extract(data_key)
                .expand(&[&COMMIT_KEY_ALGORITHM_ID, label], Len(out.len()))
                .and_then(|okm| okm.fill(out))
                .map_err(|_| CallError::text("failed to derive a key"))
        };

        let mut commit_key = [0; COMMIT_KEY_LEN];
        derive(b"COMMITKEY", &mut commit_key)?;
        verify_slices_are_equal(&commit_key, commitment).map_err(|_| {
            CallError::text(
                "derived key commitment value does not match value stored on encrypted message",
            )
        })?;

        let mut key = [0; DATA_KEY_LEN];
        derive(b"DERIVEKEY", &mut key)?;

        Self::new(&key, [1; NONCE_LEN], &COMMIT_KEY_ALGORITHM_ID)
    }

    fn open(&self, mut data: Vec<u8>) -> io::Result<Vec<u8>> {
        let nonce = Nonce::assume_unique_for_key(self.nonce);
        let len = self
            .key
            .open_in_place(nonce, Aad::from(self.aad), &mut data)
            .map_err(|_| io::Error::other("cipher: message authentication failed"))?
            .len();
        data.truncate(len);

        Ok(data)
    }
}

struct Len(usize);

impl KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

type DecryptFuture = Pin<Box<dyn Future<Output = io::Result<Vec<u8>>> + Send>>;

/// Decrypts the whole object at the first read, as Go does: the content must
/// not be used before its tag is checked.
enum DecryptedBody {
    Pending(DecryptFuture),
    Ready(io::Cursor<Vec<u8>>),
}

impl DecryptedBody {
    fn new(fut: impl Future<Output = io::Result<Vec<u8>>> + Send + 'static) -> Self {
        Self::Pending(Box::pin(fut))
    }
}

impl AsyncRead for DecryptedBody {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            match &mut *self {
                Self::Pending(fut) => {
                    let data = ready!(fut.as_mut().poll(cx));
                    // The future must not be polled again after an error.
                    *self = Self::Ready(io::Cursor::default());
                    *self = Self::Ready(io::Cursor::new(data?));
                }
                Self::Ready(data) => return Pin::new(data).poll_read(cx, buf),
            }
        }
    }
}

/// S3 returns a non-ASCII value of a header as UTF-8 that was read as Latin-1
/// and encoded again.
fn decode_double_encoding(value: &str) -> String {
    let value = decode_mime_words(value);
    if value.is_ascii() {
        return value;
    }

    let mut out = String::new();
    let mut pending = Vec::new();
    for c in value.chars() {
        if c.is_ascii() {
            out.push_str(&String::from_utf8_lossy(&pending));
            pending.clear();
            out.push(c);
        } else {
            // Go keeps the low byte of the UTF-16 unit.
            pending.push(c.encode_utf16(&mut [0; 2])[0] as u8);
        }
    }

    // Go drops characters that no ASCII character follows: a material
    // description is JSON and ends with a brace.
    out
}

/// The part of Go `mime.WordDecoder.DecodeHeader` that S3 needs: words like
/// `=?UTF-8?B?...?=` and `=?UTF-8?Q?...?=`.
fn decode_mime_words(value: &str) -> String {
    let mut out = String::new();
    let mut rest = value;

    while let Some(start) = rest.find("=?") {
        let Some((word, len)) = decode_mime_word(&rest[start..]) else {
            out.push_str(&rest[..start + 2]);
            rest = &rest[start + 2..];
            continue;
        };

        // Spaces between two words are not a part of the text.
        let is_gap = !out.is_empty() && rest[..start].trim().is_empty() && value != rest;
        if !is_gap {
            out.push_str(&rest[..start]);
        }
        out.push_str(&word);
        rest = &rest[start + len..];
    }

    out.push_str(rest);
    out
}

fn decode_mime_word(value: &str) -> Option<(String, usize)> {
    let mut parts = value.strip_prefix("=?")?.splitn(3, '?');
    let (charset, encoding, rest) = (parts.next()?, parts.next()?, parts.next()?);
    let end = rest.find("?=")?;
    let text = &rest[..end];

    let bytes = match encoding {
        "B" | "b" => BASE64_STANDARD.decode(text).ok()?,
        "Q" | "q" => {
            let mut bytes = Vec::new();
            let mut chars = text.bytes();
            while let Some(b) = chars.next() {
                bytes.push(match b {
                    b'_' => b' ',
                    b'=' => {
                        let hex = [chars.next()?, chars.next()?];
                        u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?
                    }
                    b => b,
                });
            }
            bytes
        }
        _ => return None,
    };

    let text = match charset.to_ascii_lowercase().as_str() {
        "utf-8" | "us-ascii" => String::from_utf8_lossy(&bytes).into_owned(),
        "iso-8859-1" => bytes.iter().map(|b| char::from(*b)).collect(),
        _ => return None,
    };
    let len = 2 + charset.len() + 1 + encoding.len() + 1 + end + 2;

    Some((text, len))
}

/// Takes only strings. Nothing reads the two lengths, but Go checks them: each
/// can also be an integer.
fn parse_instructions(values: Map<String, Value>) -> Result<Metadata> {
    const STRINGS: [&str; 12] = [
        "x-amz-iv",
        "x-amz-key-v2",
        "x-amz-matdesc",
        "x-amz-wrap-alg",
        "x-amz-cek-alg",
        "x-amz-c",
        "x-amz-3",
        "x-amz-m",
        "x-amz-t",
        "x-amz-w",
        "x-amz-d",
        "x-amz-i",
    ];
    const LENGTHS: [(&str, &str); 2] = [
        ("x-amz-tag-len", "tag length"),
        (
            "x-amz-unencrypted-content-length",
            "unencrypted content length",
        ),
    ];

    let mut metadata = HashMap::new();
    let mut others = HashMap::new();
    for (name, value) in values {
        let name = name.to_lowercase();
        let kind = match value {
            Value::String(value) => {
                metadata.insert(name, value);
                continue;
            }
            Value::Null => continue,
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        };

        if STRINGS.contains(&name.as_str()) {
            return Err(CallError::text(format!(
                "json: cannot unmarshal {kind} into Go struct field LaxEnvelope.{name} \
                 of type string"
            )));
        }
        others.insert(name, value.is_i64());
    }

    for (name, title) in LENGTHS {
        if others.get(name) == Some(&false) {
            return Err(CallError::text(format!(
                "failed to parse {title}: failed to parse as JSON Number"
            )));
        }
    }

    Ok(Metadata(metadata))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_encoding() {
        // `{"k":"é"}`: UTF-8 bytes C3 A9 read as Latin-1.
        for value in [
            "{\"k\":\"\u{e9}\"}",
            "=?UTF-8?B?eyJrIjoiw4PCqSJ9?=",
            "=?UTF-8?Q?{\"k\":\"=C3=83=C2=A9\"}?=",
        ] {
            let expected = if value.starts_with('=') {
                "{\"k\":\"é\"}"
            } else {
                // One byte is not a character.
                "{\"k\":\"\u{fffd}\"}"
            };
            assert_eq!(decode_double_encoding(value), expected, "{value}");
        }

        assert_eq!(decode_double_encoding("{}"), "{}");
    }
}
