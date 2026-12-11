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

/// Declares a union tagged by one string member: a variant per known tag,
/// each holding a struct of the other members, and `Unknown` keeping the
/// whole object of any other tag. Serialises through `to_value` and
/// `from_value`, like [`serde_via_value!`].
///
/// ```
/// use mitzo_protocol_support::{Extra, tagged_union};
/// #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
/// pub struct Text { pub text: String, #[serde(flatten)] pub extra: Extra }
/// tagged_union! {
///     /// A block.
///     Block: "type" { Text(Text) => "text" }
/// }
/// let b: Block = serde_json::from_str(r#"{"type":"text","text":"hi"}"#).unwrap();
/// assert!(matches!(b, Block::Text(_)));
/// let u: Block = serde_json::from_str(r#"{"type":"image","url":"u"}"#).unwrap();
/// assert_eq!(u.tag(), Some("image"));
/// ```
#[macro_export]
macro_rules! tagged_union {
    (
        $(#[$meta:meta])*
        $name:ident: $tag:literal {
            $( $(#[$vmeta:meta])* $variant:ident($ty:ty) => $text:literal ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq)]
        pub enum $name {
            $( $(#[$vmeta])* $variant($ty), )*
            /// A tag this codec does not type, or no tag: the whole object.
            Unknown($crate::serde_json::Map<String, $crate::serde_json::Value>),
        }

        impl $name {
            /// The member that tags this union.
            pub const TAG: &'static str = $tag;

            /// The tag's value, if the object has a string tag.
            pub fn tag(&self) -> Option<&str> {
                match self {
                    $( Self::$variant(_) => Some($text), )*
                    Self::Unknown(m) => $crate::tagged::tag_of(m, Self::TAG),
                }
            }

            /// Reads the union from a JSON value, which must be an object.
            pub fn from_value(
                v: $crate::serde_json::Value,
            ) -> Result<Self, $crate::serde_json::Error> {
                let $crate::serde_json::Value::Object(map) = v else {
                    return Err(<$crate::serde_json::Error as $crate::serde::de::Error>::custom(
                        concat!(stringify!($name), " must be a JSON object"),
                    ));
                };
                let tag = $crate::tagged::tag_of(&map, Self::TAG).map(str::to_owned);
                Ok(match tag.as_deref() {
                    $( Some($text) => Self::$variant($crate::tagged::from_fields(map, &[Self::TAG])?), )*
                    _ => Self::Unknown(map),
                })
            }

            /// The union as JSON.
            pub fn to_value(&self) -> $crate::serde_json::Value {
                match self {
                    $( Self::$variant(b) => $crate::tagged::to_tagged(&[(Self::TAG, $text)], b), )*
                    Self::Unknown(m) => $crate::serde_json::Value::Object(m.clone()),
                }
            }
        }

        $crate::serde_via_value!($name);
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

/// For an optional member that may also be `null`: absent is `None`, `null`
/// is `Some(None)` and a value is `Some(Some(v))`, so all three survive a
/// round trip. Use with
/// `#[serde(default, deserialize_with = "...::optional_nullable", skip_serializing_if = "Option::is_none")]`
/// on an `Option<Option<T>>`.
pub fn optional_nullable<'de, T, D>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    <Option<T> as serde::Deserialize>::deserialize(d).map(Some)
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

    #[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
    struct Tri {
        #[serde(
            default,
            deserialize_with = "optional_nullable",
            skip_serializing_if = "Option::is_none"
        )]
        m: Option<Option<u8>>,
    }

    #[test]
    fn optional_nullable_keeps_absent_null_and_value_apart() {
        for (v, want) in [
            (json!({}), None),
            (json!({"m": null}), Some(None)),
            (json!({"m": 4}), Some(Some(4))),
        ] {
            let t: Tri = serde_json::from_value(v.clone()).unwrap();
            assert_eq!(t.m, want);
            assert_eq!(serde_json::to_value(&t).unwrap(), v);
        }
        assert!(serde_json::from_value::<Tri>(json!({"m": "x"})).is_err());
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
