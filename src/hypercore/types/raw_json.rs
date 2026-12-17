//! [`RawJson`], the payload of the forward-compatible fallback variants.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};
use serde_json::value::RawValue;
use serde_transcode::Transcoder;

/// JSON the SDK does not model, kept as text so nothing is lost.
///
/// Fallback variants such as [`LedgerUpdate::Unknown`](super::LedgerUpdate::Unknown) carry
/// this when the exchange sends a shape newer than the SDK. Read it with [`RawJson::get`] or
/// parse it into your own type with [`RawJson::parse`].
#[derive(Clone)]
pub struct RawJson(Box<RawValue>);

impl RawJson {
    /// The JSON text, written compactly.
    pub fn get(&self) -> &str {
        self.0.get()
    }

    /// Parses the JSON into `T`.
    pub fn parse<T: DeserializeOwned>(&self) -> serde_json::Result<T> {
        serde_json::from_str(self.0.get())
    }

    /// Writes whatever `deserializer` holds as compact JSON text.
    fn transcode<'de, D: Deserializer<'de>>(deserializer: D) -> serde_json::Result<Self> {
        let mut text = Vec::new();
        serde_transcode::transcode(deserializer, &mut serde_json::Serializer::new(&mut text))?;
        // The serializer only writes valid UTF-8 JSON.
        let text = String::from_utf8(text).map_err(serde::de::Error::custom)?;
        RawValue::from_string(text).map(Self)
    }
}

impl fmt::Debug for RawJson {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0.get())
    }
}

impl fmt::Display for RawJson {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0.get())
    }
}

/// Equal when the compact JSON text is equal, so objects with the same fields in another order
/// are not equal.
impl PartialEq for RawJson {
    fn eq(&self, other: &Self) -> bool {
        self.0.get() == other.0.get()
    }
}

impl Eq for RawJson {}

impl FromStr for RawJson {
    type Err = serde_json::Error;

    /// Parses `s` and writes it compactly, so it compares equal to the same JSON read by the
    /// SDK.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut deserializer = serde_json::Deserializer::from_str(s);
        let raw = Self::transcode(&mut deserializer)?;
        deserializer.end()?;
        Ok(raw)
    }
}

impl<'de> Deserialize<'de> for RawJson {
    /// Transcodes instead of borrowing the text, because a bare `Box<RawValue>` cannot be read
    /// inside untagged or adjacently tagged enums: serde buffers their content first, and the
    /// buffer has lost the original text.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::transcode(deserializer).map_err(serde::de::Error::custom)
    }
}

impl Serialize for RawJson {
    /// Transcodes so it serializes as plain data in any format. A `RawValue` only serializes
    /// correctly with serde_json, and some fallbacks end up in msgpack-signed actions.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Transcoder::new(&mut serde_json::Deserializer::from_str(self.0.get())).serialize(serializer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_inside_buffered_enums() {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Either {
            #[allow(dead_code)]
            Number(u64),
            Raw(RawJson),
        }

        let Either::Raw(raw) = serde_json::from_str(r#"{ "b": 1, "a": [true, null] }"#).unwrap()
        else {
            panic!("expected the raw fallback");
        };
        assert_eq!(raw.get(), r#"{"b":1,"a":[true,null]}"#);
        assert_eq!(raw, r#"{"b": 1, "a": [true, null]}"#.parse().unwrap());
        assert!("{} trailing".parse::<RawJson>().is_err());
    }

    #[test]
    fn serializes_as_plain_data() {
        #[derive(Debug, PartialEq, Deserialize)]
        struct Shape {
            a: u64,
        }

        let raw: RawJson = r#"{"a":1}"#.parse().unwrap();
        assert_eq!(serde_json::to_string(&raw).unwrap(), r#"{"a":1}"#);

        let packed = rmp_serde::to_vec_named(&raw).unwrap();
        let unpacked: Shape = rmp_serde::from_slice(&packed).unwrap();
        assert_eq!(unpacked, Shape { a: 1 });
    }
}
