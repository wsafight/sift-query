use base64::Engine;

use crate::{ScalarValue, ValueType};

/// Dynamic result value. Unlike [`ScalarValue`], this can represent SQL NULL.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum RowValue {
    #[cfg(feature = "postgres-types")]
    ArrayI64(Vec<Option<i64>>),
    #[cfg(feature = "postgres-types")]
    ArrayText(Vec<Option<String>>),
    #[cfg(feature = "postgres-types")]
    Int8Range(crate::Int8Range),
    #[cfg(feature = "postgres-types")]
    Network(ipnet::IpNet),
    /// Presentation-only list; never a PostgreSQL array bind or cursor key.
    List(Vec<RowValue>),
    Null,
    Bool(bool),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    #[cfg(feature = "decimal")]
    Decimal(rust_decimal::Decimal),
    Text(String),
    Bytes(Vec<u8>),
    #[cfg(feature = "chrono")]
    Date(chrono::NaiveDate),
    #[cfg(feature = "chrono")]
    Time(chrono::NaiveTime),
    #[cfg(feature = "chrono")]
    DateTime(chrono::NaiveDateTime),
    #[cfg(feature = "chrono")]
    Timestamp(chrono::DateTime<chrono::Utc>),
    #[cfg(feature = "uuid")]
    Uuid(uuid::Uuid),
    #[cfg(feature = "json")]
    Json(serde_json::Value),
}

impl RowValue {
    #[must_use]
    pub fn value_type(&self) -> Option<ValueType> {
        match self {
            Self::Null | Self::List(_) => None,
            Self::Bool(_) => Some(ValueType::Bool),
            Self::I32(_) => Some(ValueType::I32),
            Self::I64(_) => Some(ValueType::I64),
            Self::F32(_) => Some(ValueType::F32),
            Self::F64(_) => Some(ValueType::F64),
            #[cfg(feature = "decimal")]
            Self::Decimal(_) => Some(ValueType::Decimal),
            Self::Text(_) => Some(ValueType::Text),
            Self::Bytes(_) => Some(ValueType::Bytes),
            #[cfg(feature = "chrono")]
            Self::Date(_) => Some(ValueType::Date),
            #[cfg(feature = "chrono")]
            Self::Time(_) => Some(ValueType::Time),
            #[cfg(feature = "chrono")]
            Self::DateTime(_) => Some(ValueType::DateTime),
            #[cfg(feature = "chrono")]
            Self::Timestamp(_) => Some(ValueType::Timestamp),
            #[cfg(feature = "uuid")]
            Self::Uuid(_) => Some(ValueType::Uuid),
            #[cfg(feature = "json")]
            Self::Json(_) => Some(ValueType::Json),
            #[cfg(feature = "postgres-types")]
            Self::ArrayI64(_) => Some(ValueType::ArrayI64),
            #[cfg(feature = "postgres-types")]
            Self::ArrayText(_) => Some(ValueType::ArrayText),
            #[cfg(feature = "postgres-types")]
            Self::Int8Range(_) => Some(ValueType::Int8Range),
            #[cfg(feature = "postgres-types")]
            Self::Network(_) => Some(ValueType::Network),
        }
    }

    /// Canonical external text used by CSV's default formatter. JSON uses
    /// compact JSON, bytes use unpadded base64url, and timestamps use RFC 3339.
    #[must_use]
    pub fn to_external_text(&self) -> String {
        match self {
            #[cfg(feature = "postgres-types")]
            Self::ArrayI64(value) => serde_json::to_string(value).expect("integer array"),
            #[cfg(feature = "postgres-types")]
            Self::ArrayText(value) => serde_json::to_string(value).expect("text array"),
            #[cfg(feature = "postgres-types")]
            Self::Int8Range(value) => value.to_string(),
            #[cfg(feature = "postgres-types")]
            Self::Network(value) => value.to_string(),
            Self::List(values) => format!(
                "[{}]",
                values.iter().map(json_text).collect::<Vec<_>>().join(",")
            ),
            Self::Null => String::new(),
            Self::Bool(value) => value.to_string(),
            Self::I32(value) => value.to_string(),
            Self::I64(value) => value.to_string(),
            Self::F32(value) => value.to_string(),
            Self::F64(value) => value.to_string(),
            Self::Text(value) => value.clone(),
            Self::Bytes(value) => base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value),
            #[cfg(feature = "decimal")]
            Self::Decimal(value) => value.to_string(),
            #[cfg(feature = "chrono")]
            Self::Date(value) => value.format("%Y-%m-%d").to_string(),
            #[cfg(feature = "chrono")]
            Self::Time(value) => value.format("%H:%M:%S%.f").to_string(),
            #[cfg(feature = "chrono")]
            Self::DateTime(value) => value.format("%Y-%m-%dT%H:%M:%S%.f").to_string(),
            #[cfg(feature = "chrono")]
            Self::Timestamp(value) => value.to_rfc3339(),
            #[cfg(feature = "uuid")]
            Self::Uuid(value) => value.to_string(),
            #[cfg(feature = "json")]
            Self::Json(value) => value.to_string(),
        }
    }
}

impl From<ScalarValue> for RowValue {
    fn from(value: ScalarValue) -> Self {
        match value {
            #[cfg(feature = "postgres-types")]
            ScalarValue::ArrayI64(value) => Self::ArrayI64(value),
            #[cfg(feature = "postgres-types")]
            ScalarValue::ArrayText(value) => Self::ArrayText(value),
            #[cfg(feature = "postgres-types")]
            ScalarValue::Int8Range(value) => Self::Int8Range(*value),
            #[cfg(feature = "postgres-types")]
            ScalarValue::Network(value) => Self::Network(*value),
            ScalarValue::Bool(value) => Self::Bool(value),
            ScalarValue::I32(value) => Self::I32(value),
            ScalarValue::I64(value) => Self::I64(value),
            ScalarValue::F32(value) => Self::F32(value),
            ScalarValue::F64(value) => Self::F64(value),
            ScalarValue::Text(value) => Self::Text(value),
            ScalarValue::Bytes(value) => Self::Bytes(value),
            #[cfg(feature = "decimal")]
            ScalarValue::Decimal(value) => Self::Decimal(value),
            #[cfg(feature = "chrono")]
            ScalarValue::Date(value) => Self::Date(value),
            #[cfg(feature = "chrono")]
            ScalarValue::Time(value) => Self::Time(value),
            #[cfg(feature = "chrono")]
            ScalarValue::DateTime(value) => Self::DateTime(value),
            #[cfg(feature = "chrono")]
            ScalarValue::Timestamp(value) => Self::Timestamp(value),
            #[cfg(feature = "uuid")]
            ScalarValue::Uuid(value) => Self::Uuid(value),
            #[cfg(feature = "json")]
            ScalarValue::Json(value) => Self::Json(*value),
        }
    }
}

fn json_text(value: &RowValue) -> String {
    match value {
        RowValue::Null => "null".to_owned(),
        RowValue::Bool(_) | RowValue::I32(_) => value.to_external_text(),
        RowValue::F32(number) if number.is_finite() => number.to_string(),
        RowValue::F64(number) if number.is_finite() => number.to_string(),
        RowValue::F32(_) | RowValue::F64(_) => "null".to_owned(),
        RowValue::List(_) => value.to_external_text(),
        #[cfg(feature = "json")]
        RowValue::Json(json) => json.to_string(),
        _ => {
            use std::fmt::Write;
            let mut output = String::from("\"");
            for character in value.to_external_text().chars() {
                match character {
                    '"' => output.push_str("\\\""),
                    '\\' => output.push_str("\\\\"),
                    character if character <= '\u{1f}' => {
                        write!(&mut output, "\\u{:04x}", u32::from(character))
                            .expect("writing to String cannot fail");
                    }
                    character => output.push(character),
                }
            }
            output.push('"');
            output
        }
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for RowValue {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::Error as _;
        match self {
            Self::List(values) => serde::Serialize::serialize(values, serializer),
            #[cfg(feature = "postgres-types")]
            Self::ArrayI64(values) => serde::Serialize::serialize(
                &values
                    .iter()
                    .map(|value| value.map(|value| value.to_string()))
                    .collect::<Vec<_>>(),
                serializer,
            ),
            #[cfg(feature = "postgres-types")]
            Self::ArrayText(values) => serde::Serialize::serialize(values, serializer),
            #[cfg(feature = "postgres-types")]
            Self::Int8Range(value) => serializer.serialize_str(&value.to_string()),
            #[cfg(feature = "postgres-types")]
            Self::Network(value) => serializer.serialize_str(&value.to_string()),
            Self::Null => serializer.serialize_none(),
            Self::Bool(value) => serializer.serialize_bool(*value),
            Self::I32(value) => serializer.serialize_i32(*value),
            // Preserve exact values for JavaScript and other IEEE-754 consumers.
            Self::I64(value) => serializer.serialize_str(&value.to_string()),
            Self::F32(value) if value.is_finite() => serializer.serialize_f32(*value),
            Self::F64(value) if value.is_finite() => serializer.serialize_f64(*value),
            Self::F32(_) | Self::F64(_) => {
                Err(S::Error::custom("non-finite floats cannot be serialized"))
            }
            #[cfg(feature = "decimal")]
            Self::Decimal(value) => serializer.serialize_str(&value.to_string()),
            Self::Text(value) => serializer.serialize_str(value),
            Self::Bytes(value) => serializer
                .serialize_str(&base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(value)),
            #[cfg(feature = "chrono")]
            Self::Date(value) => serializer.serialize_str(&value.format("%Y-%m-%d").to_string()),
            #[cfg(feature = "chrono")]
            Self::Time(value) => serializer.serialize_str(&value.format("%H:%M:%S%.f").to_string()),
            #[cfg(feature = "chrono")]
            Self::DateTime(value) => {
                serializer.serialize_str(&value.format("%Y-%m-%dT%H:%M:%S%.f").to_string())
            }
            #[cfg(feature = "chrono")]
            Self::Timestamp(value) => serializer.serialize_str(&value.to_rfc3339()),
            #[cfg(feature = "uuid")]
            Self::Uuid(value) => serializer.serialize_str(&value.to_string()),
            #[cfg(feature = "json")]
            Self::Json(value) => value.serialize(serializer),
        }
    }
}
