//! The JSON-RPC layer: ids, the four message shapes, and responses.
//!
//! Codex's app-server speaks JSON-RPC 2.0 without the `"jsonrpc"` member,
//! one object per line. What a line is follows from its members:
//!
//! | Members | Message |
//! |---|---|
//! | `method` and `id` | a request |
//! | `method`, no `id` | a notification |
//! | `id` and `result`, no `method` | a response |
//! | `id` and `error`, no `method` | an error response |
//!
//! Anything else is not a protocol message ([`DecodeStage::Envelope`]).
//!
//! [`DecodeStage::Envelope`]: mitzo_protocol_support::DecodeStage::Envelope

use mitzo_protocol_support::redact::{Redacted, RedactedMap};
use mitzo_protocol_support::tagged::optional_nullable;
use mitzo_protocol_support::{DecodeError, Extra, json_kind};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// A request's id: the sender chooses it, the answer repeats it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    /// A number. Codex numbers its own requests from 0.
    Integer(i64),
    /// A string.
    String(String),
}

impl std::fmt::Display for RequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RequestId::Integer(n) => write!(f, "{n}"),
            RequestId::String(s) => write!(f, "{s:?}"),
        }
    }
}

impl From<i64> for RequestId {
    fn from(n: i64) -> Self {
        RequestId::Integer(n)
    }
}

impl From<&str> for RequestId {
    fn from(s: &str) -> Self {
        RequestId::String(s.to_string())
    }
}

/// The `error` member of an error response.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    /// A JSON-RPC error code: -32700 parse error, -32600 invalid request,
    /// -32601 method not found, -32602 invalid params, -32603 internal error.
    pub code: i64,
    pub message: String,
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub data: Option<Option<Value>>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// JSON-RPC's code for a request the receiver refuses to carry out, used by
/// [`ErrorResponse::refuse`]. Codex reads any error response to one of its
/// requests as the request failing.
pub const REFUSED: i64 = -32000;

/// A successful answer to a request.
#[derive(Clone, PartialEq)]
pub struct Response {
    pub id: RequestId,
    /// The method's result. Read it with [`Response::result_as`], knowing
    /// from the id which request this answers.
    pub result: Value,
    /// Members besides `id` and `result`.
    pub extra: Extra,
}

impl Response {
    /// The answer to request `id` with `result`.
    ///
    /// # Panics
    ///
    /// If `result` does not serialise to JSON, which for the types in this
    /// crate would be a bug.
    pub fn new<T: Serialize>(id: RequestId, result: &T) -> Self {
        Response {
            id,
            result: serde_json::to_value(result).expect("a result serialises"),
            extra: Extra::new(),
        }
    }

    /// The result read as `T`.
    pub fn result_as<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        T::deserialize(&self.result)
    }

    pub(crate) fn from_map(mut map: Map<String, Value>) -> Result<Self, serde_json::Error> {
        let id = take::<RequestId>(&mut map, "id")?;
        let result = map
            .remove("result")
            .ok_or_else(|| serde::de::Error::missing_field("result"))?;
        Ok(Response {
            id,
            result,
            extra: map,
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = self.extra.clone();
        m.insert("id".into(), id_value(&self.id));
        m.insert("result".into(), self.result.clone());
        Value::Object(m)
    }
}

/// A failed answer to a request.
#[derive(Clone, PartialEq)]
pub struct ErrorResponse {
    pub id: RequestId,
    pub error: RpcError,
    /// Members besides `id` and `error`.
    pub extra: Extra,
}

impl ErrorResponse {
    /// An error answer to request `id`.
    pub fn new(id: RequestId, code: i64, message: impl Into<String>) -> Self {
        ErrorResponse {
            id,
            error: RpcError {
                code,
                message: message.into(),
                data: None,
                extra: Extra::new(),
            },
            extra: Extra::new(),
        }
    }

    /// Refuses request `id`: how a host turns down a server request its
    /// policy does not allow, whatever the method.
    pub fn refuse(id: RequestId, message: impl Into<String>) -> Self {
        Self::new(id, REFUSED, message)
    }

    pub(crate) fn from_map(mut map: Map<String, Value>) -> Result<Self, serde_json::Error> {
        let id = take::<RequestId>(&mut map, "id")?;
        let error = take::<RpcError>(&mut map, "error")?;
        Ok(ErrorResponse {
            id,
            error,
            extra: map,
        })
    }

    pub(crate) fn to_value(&self) -> Value {
        let mut m = self.extra.clone();
        m.insert("id".into(), id_value(&self.id));
        m.insert(
            "error".into(),
            serde_json::to_value(&self.error).expect("an error serialises"),
        );
        Value::Object(m)
    }
}

/// Prints the result with credentials hidden (see
/// [`mitzo_protocol_support::redact`]): an answer to a token refresh carries
/// one.
impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Response")
            .field("id", &self.id)
            .field("result", &Redacted(&self.result))
            .field("extra", &RedactedMap(&self.extra))
            .finish()
    }
}

/// Prints the error with credentials hidden.
impl std::fmt::Debug for ErrorResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let error = serde_json::to_value(&self.error).expect("an error serialises");
        f.debug_struct("ErrorResponse")
            .field("id", &self.id)
            .field("error", &Redacted(&error))
            .field("extra", &RedactedMap(&self.extra))
            .finish()
    }
}

pub(crate) fn id_value(id: &RequestId) -> Value {
    serde_json::to_value(id).expect("an id serialises")
}

/// Removes and deserialises a required member.
pub(crate) fn take<T: DeserializeOwned>(
    map: &mut Map<String, Value>,
    key: &'static str,
) -> Result<T, serde_json::Error> {
    let v = map
        .remove(key)
        .ok_or_else(|| serde::de::Error::missing_field(key))?;
    serde_json::from_value(v)
}

/// Which of the four shapes a JSON-RPC object has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    Request(String),
    Notification(String),
    Response,
    Error,
}

impl Shape {
    /// The name a body error reports: the method, or `response` / `error`.
    pub(crate) fn label(&self) -> &str {
        match self {
            Shape::Request(m) | Shape::Notification(m) => m,
            Shape::Response => "response",
            Shape::Error => "error",
        }
    }
}

/// Classifies a parsed line by its members.
pub(crate) fn classify(v: &Value, line: &str) -> Result<Shape, DecodeError> {
    let Value::Object(m) = v else {
        return Err(DecodeError::envelope(
            format!("expected a JSON object, got {}", json_kind(v)),
            line,
        ));
    };
    match m.get("method") {
        Some(Value::String(method)) => Ok(if m.contains_key("id") {
            Shape::Request(method.clone())
        } else {
            Shape::Notification(method.clone())
        }),
        Some(other) => Err(DecodeError::envelope(
            format!("`method` must be a string, not {other}"),
            line,
        )),
        None => match (
            m.contains_key("id"),
            m.contains_key("result"),
            m.contains_key("error"),
        ) {
            (true, true, false) => Ok(Shape::Response),
            (true, false, true) => Ok(Shape::Error),
            (false, _, _) => Err(DecodeError::envelope(
                "no `method` and no `id` member",
                line,
            )),
            (true, true, true) => Err(DecodeError::envelope(
                "both `result` and `error` members",
                line,
            )),
            (true, false, false) => Err(DecodeError::envelope(
                "an `id` with neither `method`, `result` nor `error`",
                line,
            )),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mitzo_protocol_support::DecodeStage;
    use serde_json::json;

    #[test]
    fn shapes_follow_the_members() {
        let shape = |v: Value| classify(&v, "x");
        assert_eq!(
            shape(json!({"id": 1, "method": "a"})).unwrap(),
            Shape::Request("a".into())
        );
        assert_eq!(
            shape(json!({"method": "a"})).unwrap(),
            Shape::Notification("a".into())
        );
        assert_eq!(
            shape(json!({"id": 1, "result": {}})).unwrap(),
            Shape::Response
        );
        assert_eq!(
            shape(json!({"id": "x", "error": {}})).unwrap(),
            Shape::Error
        );
        for bad in [
            json!([]),
            json!({}),
            json!({"method": 1}),
            json!({"id": 1}),
            json!({"id": 1, "result": 1, "error": {}}),
            json!({"result": 1}),
        ] {
            assert_eq!(shape(bad).unwrap_err().stage, DecodeStage::Envelope);
        }
    }

    #[test]
    fn a_refusal_answers_any_id() {
        let r = ErrorResponse::refuse(RequestId::Integer(0), "not allowed here");
        assert_eq!(
            r.to_value(),
            json!({"id": 0, "error": {"code": REFUSED, "message": "not allowed here"}})
        );
        let r = ErrorResponse::refuse("abc".into(), "no");
        assert_eq!(r.to_value()["id"], json!("abc"));
    }
}
