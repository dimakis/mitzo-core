//! Method names and their params.
//!
//! Every method of the pinned version is known by name: the closed list is
//! the schema summary committed at `schema/0.171.0.json`, generated from
//! `codex app-server generate-json-schema --experimental` by
//! `scripts/schema-summary.py`. A method this codec types is decoded
//! strictly; a method the schema has but this codec does not type is
//! `Named`, its params kept as they are; any other method is `Unknown`. So
//! "unknown" means "not in the pinned schema", which the kernel treats as a
//! protocol violation.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// The schema summary of the pinned version.
pub const SCHEMA_SUMMARY: &str = include_str!("../schema/0.171.0.json");

/// Which list a method belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MethodKind {
    /// A request the host sends.
    ClientRequest,
    /// A notification the host sends.
    ClientNotification,
    /// A request Codex sends.
    ServerRequest,
    /// A notification Codex sends.
    ServerNotification,
}

impl MethodKind {
    /// The summary's key for this list.
    pub fn summary_key(self) -> &'static str {
        match self {
            MethodKind::ClientRequest => "client_requests",
            MethodKind::ClientNotification => "client_notifications",
            MethodKind::ServerRequest => "server_requests",
            MethodKind::ServerNotification => "server_notifications",
        }
    }

    const ALL: [MethodKind; 4] = [
        MethodKind::ClientRequest,
        MethodKind::ClientNotification,
        MethodKind::ServerRequest,
        MethodKind::ServerNotification,
    ];
}

fn known_names() -> &'static [BTreeSet<String>; 4] {
    static KNOWN: OnceLock<[BTreeSet<String>; 4]> = OnceLock::new();
    KNOWN.get_or_init(|| {
        // The summary is part of this crate's source; tests read it the same
        // way, so a summary that does not parse fails every test.
        let v: Value = serde_json::from_str(SCHEMA_SUMMARY).expect("the schema summary is JSON");
        MethodKind::ALL.map(|k| {
            v[k.summary_key()]
                .as_object()
                .expect("the schema summary lists each kind of method")
                .keys()
                .cloned()
                .collect()
        })
    })
}

/// Whether `method` is in the pinned schema's list of `kind`.
pub fn is_known(kind: MethodKind, method: &str) -> bool {
    let i = MethodKind::ALL
        .iter()
        .position(|k| *k == kind)
        .expect("every kind is listed");
    known_names()[i].contains(method)
}

/// Every method name of `kind` in the pinned schema.
pub fn known(kind: MethodKind) -> impl Iterator<Item = &'static str> {
    let i = MethodKind::ALL
        .iter()
        .position(|k| *k == kind)
        .expect("every kind is listed");
    known_names()[i].iter().map(String::as_str)
}

/// A method's params: present for every typed method but one
/// (`initialized`), which has none.
pub trait Params: Sized {
    /// Reads the `params` member, `None` when it is absent.
    fn from_params(params: Option<Value>) -> Result<Self, serde_json::Error>;
    /// The `params` member to write, `None` to leave it out.
    fn to_params(&self) -> Option<Value>;
}

/// The params of a method that takes none. A `params` member is refused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoParams;

impl Params for NoParams {
    fn from_params(params: Option<Value>) -> Result<Self, serde_json::Error> {
        match params {
            None => Ok(NoParams),
            Some(_) => Err(serde::de::Error::custom("this method takes no params")),
        }
    }

    fn to_params(&self) -> Option<Value> {
        None
    }
}

/// Implements [`Params`] for types sent as a required `params` object.
macro_rules! object_params {
    ($($t:ty),* $(,)?) => {
        $(
            impl $crate::methods::Params for $t {
                fn from_params(
                    params: Option<serde_json::Value>,
                ) -> Result<Self, serde_json::Error> {
                    $crate::methods::required_params(params)
                }
                fn to_params(&self) -> Option<serde_json::Value> {
                    Some($crate::methods::to_object(self))
                }
            }
        )*
    };
}
pub(crate) use object_params;

pub(crate) fn required_params<T: DeserializeOwned>(
    params: Option<Value>,
) -> Result<T, serde_json::Error> {
    let p = params.ok_or_else(|| serde::de::Error::missing_field("params"))?;
    serde_json::from_value(p)
}

pub(crate) fn to_object<T: Serialize>(t: &T) -> Value {
    // Every params type is a struct with string keys; failing to serialise
    // would be a bug in this crate.
    serde_json::to_value(t).expect("params serialise")
}

/// The union of one kind's methods: a variant for each typed method, then
/// `Named` and `Unknown`.
pub trait MethodUnion: Sized {
    /// The list these methods belong to.
    const KIND: MethodKind;
    /// Reads a method and its params.
    fn from_parts(method: String, params: Option<Value>) -> Result<Self, serde_json::Error>;
    /// The method name.
    fn method(&self) -> &str;
    /// The `params` member to write.
    fn params(&self) -> Option<Value>;
}

macro_rules! method_union {
    (
        $(#[$meta:meta])*
        $name:ident: $kind:expr;
        $( $(#[$vmeta:meta])* $variant:ident($ty:ty) => $method:literal ),* $(,)?
    ) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq)]
        pub enum $name {
            $( $(#[$vmeta])* $variant($ty), )*
            /// A method of the pinned schema that this codec does not type.
            /// Its params are kept as they are.
            Named {
                method: String,
                params: Option<serde_json::Value>,
            },
            /// A method not in the pinned schema: a protocol violation for
            /// the version this codec is pinned to.
            Unknown {
                method: String,
                params: Option<serde_json::Value>,
            },
        }

        /// Prints the method and its params with credentials hidden (see
        /// [`mitzo_protocol_support::redact`]): `account/login/start`, for
        /// one, carries an API key or a token.
        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                use $crate::methods::MethodUnion;
                let params = self.params();
                f.debug_struct(stringify!($name))
                    .field("method", &self.method())
                    .field(
                        "params",
                        &params
                            .as_ref()
                            .map(mitzo_protocol_support::redact::Redacted),
                    )
                    .finish()
            }
        }

        impl $name {
            /// The method names this codec types.
            pub const TYPED: &'static [&'static str] = &[$($method),*];
        }

        impl $crate::methods::MethodUnion for $name {
            const KIND: $crate::methods::MethodKind = $kind;

            fn from_parts(
                method: String,
                params: Option<serde_json::Value>,
            ) -> Result<Self, serde_json::Error> {
                Ok(match method.as_str() {
                    $( $method => Self::$variant(
                        <$ty as $crate::methods::Params>::from_params(params)?,
                    ), )*
                    m if $crate::methods::is_known($kind, m) => Self::Named { method, params },
                    _ => Self::Unknown { method, params },
                })
            }

            fn method(&self) -> &str {
                match self {
                    $( Self::$variant(_) => $method, )*
                    Self::Named { method, .. } | Self::Unknown { method, .. } => method,
                }
            }

            fn params(&self) -> Option<serde_json::Value> {
                match self {
                    $( Self::$variant(p) => $crate::methods::Params::to_params(p), )*
                    Self::Named { params, .. } | Self::Unknown { params, .. } => params.clone(),
                }
            }
        }
    };
}
pub(crate) use method_union;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_lists_every_kind() {
        assert!(is_known(MethodKind::ClientRequest, "turn/steer"));
        assert!(is_known(MethodKind::ClientNotification, "initialized"));
        assert!(is_known(
            MethodKind::ServerRequest,
            "item/commandExecution/requestApproval"
        ));
        assert!(is_known(MethodKind::ServerNotification, "turn/completed"));
        assert!(!is_known(MethodKind::ServerNotification, "turn/steer"));
        assert_eq!(known(MethodKind::ServerRequest).count(), 10);
    }

    #[test]
    fn no_params_refuses_a_params_member() {
        assert!(NoParams::from_params(None).is_ok());
        assert!(NoParams::from_params(Some(serde_json::json!({}))).is_err());
    }
}
