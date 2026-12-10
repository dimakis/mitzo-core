//! Helpers for the protocol's tagged unions.
//!
//! The protocol tags objects with a string member (`type`, `subtype`,
//! `behavior`) and adds new tags over time. serde's internally tagged enums
//! cannot keep an unknown variant's whole object, so the unions in this crate
//! dispatch on the tag by hand through a [`serde_json::Value`]: a known tag
//! deserialises its fields strictly, an unknown tag keeps the object.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// The string value of `key` in `map`, if it is a string.
pub(crate) fn tag_of<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key).and_then(Value::as_str)
}

/// Deserialises a known variant from its object with the tag members removed,
/// so they do not land in the variant's `extra` map.
pub(crate) fn from_fields<T: DeserializeOwned>(
    mut map: Map<String, Value>,
    tags: &[&str],
) -> Result<T, serde_json::Error> {
    for t in tags {
        map.remove(*t);
    }
    serde_json::from_value(Value::Object(map))
}

/// Serialises a known variant as an object carrying the given tag members.
pub(crate) fn to_tagged<T: Serialize>(tags: &[(&str, &str)], fields: &T) -> Value {
    // Every type passed here serialises to an object with string keys, which
    // cannot fail; a failure would be a bug in this crate.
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
/// `to_value` and `from_value` methods.
macro_rules! serde_via_value {
    ($t:ty) => {
        impl serde::Serialize for $t {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                self.to_value().serialize(s)
            }
        }
        impl<'de> serde::Deserialize<'de> for $t {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let v = serde_json::Value::deserialize(d)?;
                Self::from_value(v).map_err(serde::de::Error::custom)
            }
        }
    };
}
pub(crate) use serde_via_value;

/// For a member that is always present but may be `null`. With
/// `deserialize_with`, serde stops treating a missing `Option` member as
/// `None`, so absence is an error instead of becoming `null` on encoding.
pub(crate) fn nullable<'de, T, D>(d: D) -> Result<Option<T>, D::Error>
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
pub(crate) fn present<'de, T, D>(d: D) -> Result<Option<T>, D::Error>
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
