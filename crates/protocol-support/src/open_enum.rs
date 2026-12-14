//! String sets a protocol documents as open: known values get a variant, any
//! other value is kept verbatim as `Other`.

/// Declares an open string set.
///
/// ```
/// mitzo_protocol_support::open_enum! {
///     /// How a turn ended.
///     Outcome {
///         /// It finished.
///         Done => "done",
///     }
/// }
/// assert_eq!(Outcome::from("done"), Outcome::Done);
/// assert_eq!(Outcome::from("later").as_str(), "later");
/// ```
///
/// The type serialises as its string and deserialises from any string; a
/// value of another JSON type is refused.
#[macro_export]
macro_rules! open_enum {
    (
        $(#[$meta:meta])*
        $name:ident { $( $(#[$vmeta:meta])* $variant:ident => $text:literal ),* $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $( $(#[$vmeta])* $variant, )*
            /// A value this version of the codec does not know, kept verbatim.
            Other(String),
        }

        impl $name {
            /// The protocol's spelling.
            pub fn as_str(&self) -> &str {
                match self {
                    $( Self::$variant => $text, )*
                    Self::Other(s) => s,
                }
            }
        }

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                match s {
                    $( $text => Self::$variant, )*
                    other => Self::Other(other.to_string()),
                }
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl $crate::serde::Serialize for $name {
            fn serialize<S: $crate::serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> $crate::serde::Deserialize<'de> for $name {
            fn deserialize<D: $crate::serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = <String as $crate::serde::Deserialize>::deserialize(d)?;
                Ok(Self::from(s.as_str()))
            }
        }
    };
}

#[cfg(test)]
mod tests {
    crate::open_enum! {
        /// A test set.
        Mode {
            /// One.
            Plan => "plan",
            /// Two.
            Auto => "auto",
        }
    }

    #[test]
    fn known_and_unknown_values_round_trip() {
        for s in ["plan", "auto", "someFutureMode"] {
            let m: Mode = serde_json::from_value(serde_json::json!(s)).unwrap();
            assert_eq!(serde_json::to_value(&m).unwrap(), serde_json::json!(s));
        }
        assert_eq!(Mode::from("plan"), Mode::Plan);
        assert_eq!(Mode::from("x"), Mode::Other("x".to_string()));
        assert_eq!(Mode::Auto.to_string(), "auto");
    }

    #[test]
    fn a_non_string_is_refused() {
        assert!(serde_json::from_value::<Mode>(serde_json::json!(3)).is_err());
    }
}
