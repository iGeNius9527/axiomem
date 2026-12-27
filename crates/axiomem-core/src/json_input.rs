//! An assertion must have one unambiguous meaning before it is compared,
//! authorized or hashed. Default JSON maps can silently keep the last value.

use serde::de::{Error, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use std::fmt;

struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        input.deserialize_any(UniqueVisitor).map(Self)
    }
}

struct UniqueVisitor;

impl<'de> Visitor<'de> for UniqueVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON with unique object keys")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut fields: M) -> Result<Value, M::Error> {
        let mut result = Map::new();
        while let Some(key) = fields.next_key::<String>()? {
            if result.contains_key(&key) {
                return Err(M::Error::custom("duplicate JSON object key"));
            }
            result.insert(key, fields.next_value::<Unique>()?.0);
        }
        Ok(Value::Object(result))
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut sequence: S) -> Result<Value, S::Error> {
        let mut items = Vec::new();
        while let Some(item) = sequence.next_element::<Unique>()? {
            items.push(item.0);
        }
        Ok(Value::Array(items))
    }

    fn visit_bool<E: Error>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E: Error>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_u64<E: Error>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_f64<E: Error>(self, value: f64) -> Result<Value, E> {
        serde_json::Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| E::custom("non-finite JSON number"))
    }

    fn visit_str<E: Error>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_unit<E: Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
}

/// Parse untrusted JSON without discarding duplicate keys, even inside a
/// nested roster, plan, set of observations or model-supplied tool call.
pub fn parse_unique_json(raw: &str) -> serde_json::Result<Value> {
    serde_json::from_str::<Unique>(raw).map(|wrapped| wrapped.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_keys_after_unescaping_at_every_depth() {
        for text in [
            r#"{"expected":0,"expected":1}"#,
            r#"{"tasks":[{"goal":"x","goal":"x"}]}"#,
            r#"{"claims":{"a":{"n":49,"\u006e":51}}}"#,
        ] {
            assert!(parse_unique_json(text)
                .unwrap_err()
                .to_string()
                .contains("duplicate"));
        }
        let text = r#"[true, null, -10, 12.5, {"x":"说明"}, {"x":18446744073709551615}]"#;
        assert_eq!(
            parse_unique_json(text).unwrap(),
            serde_json::from_str::<Value>(text).unwrap()
        );
    }
}
