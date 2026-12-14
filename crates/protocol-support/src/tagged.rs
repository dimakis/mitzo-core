//! Helpers for a protocol's tagged unions.
//!
//! The harness protocols tag objects with a string member (`type`, `subtype`,
//! `behavior`, `method`) and add new tags over time. serde's internally tagged
//! enums cannot keep an unknown variant's whole object, so the codecs dispatch
//! on the tag by hand through a [`serde_json::Value`]: a known tag
//! deserialises its fields strictly, an unknown tag keeps the object.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// The string value of `key` in `map`, if it is a string.
pub fn tag_of<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key).and_then(Value::as_str)
}

/// Deserialises a known variant from its object with the tag members removed,
/// so they do not land in the variant's `extra` map.
pub fn from_fields<T: DeserializeOwned>(
    mut map: Map<String, Value>,
    tags: &[&str],
) -> Result<T, serde_json::Error> {
    for t in tags {
        map.remove(*t);
    }
    serde_json::from_value(Value::Object(map))
}

/// Serialises a known variant as an object carrying the given tag members.
///
/// # Panics
///
/// If `fields` does not serialise to a JSON object. Every type a codec passes
/// here is a struct with string keys, so that would be a bug in the codec.
pub fn to_tagged<T: Serialize>(tags: &[(&str, &str)], fields: &T) -> Value {
    let fields = match serde_json::to_value(fields) {
        Ok(Value::Object(m)) => m,
        Ok(other) => unreachable!("tagged variant serialised to a non-object: {other}"),
        Err(e) => unreachable!("tagged variant failed to serialise: {e}"),
    };
    let mut out = Map::with_capacity(fields.len() + tags.len());
    for (k, v) in tags {
        out.insert((*k).to_string(), Value::String((*v).to_string()));
    }
    for (k, v) in fields {
        // A tag member wins over a same-named entry someone put in `extra`.
        if !tags.iter().any(|(t, _)| *t == k) {
            out.insert(k, v);
        }
    }
    Value::Object(out)
}

/// Implements `Serialize` and `Deserialize` for a union through its
/// `to_value(&self) -> Value` and
/// `from_value(Value) -> Result<Self, serde_json::Error>` methods.
#[macro_export]
macro_rules! serde_via_value {
    ($t:ty) => {
        impl $crate::serde::Serialize for $t {
            fn serialize<S: $crate::serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                $crate::serde::Serialize::serialize(&self.to_value(), s)
            }
        }
        impl<'de> $crate::serde::Deserialize<'de> for $t {
            fn deserialize<D: $crate::serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let v = <$crate::serde_json::Value as $crate::serde::Deserialize>::deserialize(d)?;
                Self::from_value(v).map_err(<D::Error as $crate::serde::de::Error>::custom)
            }
        }
    };
}

/// For a member that is always present but may be `null`. With
/// `deserialize_with`, serde stops treating a missing `Option` member as
/// `None`, so absence is an error instead of becoming `null` on encoding.
pub fn nullable<'de, T, D>(d: D) -> Result<Option<T>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    <Option<T> as serde::Deserialize>::deserialize(d)
}

/// For an optional member that the protocol never sends as `null`: absent is
/// `None`, a value is `Some`, and `null` is an error. A plain `Option` would
/// read `null` as `None` and then leave the member out when encoding, which
/// would lose it.
pub fn present<'de, T, D>(d: D) -> Result<Option<T>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    match <Option<T> as serde::Deserialize>::deserialize(d)? {
        Some(v) => Ok(Some(v)),
        None => Err(serde::de::Error::custom(
            "null where the protocol sends a value or nothing",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
    struct Fields {
        a: u8,
        #[serde(flatten)]
        extra: Map<String, Value>,
    }

    #[test]
    fn tags_are_removed_on_decode_and_win_on_encode() {
        let Value::Object(map) = json!({"type": "x", "a": 1, "b": 2}) else {
            unreachable!()
        };
        assert_eq!(tag_of(&map, "type"), Some("x"));
        let f: Fields = from_fields(map, &["type"]).unwrap();
        assert!(!f.extra.contains_key("type"));
        let mut f = f;
        f.extra.insert("type".into(), json!("spoofed"));
        assert_eq!(
            to_tagged(&[("type", "x")], &f),
            json!({"type": "x", "a": 1, "b": 2})
        );
    }

    #[derive(serde::Deserialize, Debug)]
    struct Opt {
        #[serde(default, deserialize_with = "present")]
        p: Option<u8>,
        #[serde(deserialize_with = "nullable")]
        n: Option<u8>,
    }

    #[test]
    fn present_refuses_null_and_nullable_requires_the_member() {
        let o = serde_json::from_value::<Opt>(json!({"n": null})).unwrap();
        assert_eq!((o.p, o.n), (None, None));
        let o = serde_json::from_value::<Opt>(json!({"p": 2, "n": 3})).unwrap();
        assert_eq!((o.p, o.n), (Some(2), Some(3)));
        assert!(serde_json::from_value::<Opt>(json!({"p": null, "n": 1})).is_err());
        assert!(serde_json::from_value::<Opt>(json!({"p": 1})).is_err());
    }
}
