//! The JSON-RPC 2.0 envelope, as the client wire uses it.
//!
//! - Every refusal is error [`REFUSED`] with the refusal object as `data`.
//! - A line that is not JSON gets [`PARSE_ERROR`] with a null `id` and no
//!   `data`; the connection stays open.
//! - No batch arrays.

use serde_json::{Map, Value, json};

use crate::wipe::Wiped;

/// The error code of every refusal.
pub const REFUSED: i64 = -32000;
/// The error code for a line that is not JSON.
pub const PARSE_ERROR: i64 = -32700;

/// A request's ID: a string or a number, echoed in the answer.
pub type RequestId = Value;

/// A client's request, as the server reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// Its ID.
    pub id: RequestId,
    /// The method.
    pub method: String,
    /// The params: an object (absent params read as an empty one).
    pub params: Value,
}

/// Why a line is not a request.
#[derive(Debug, Clone, PartialEq)]
pub enum BadRequest {
    /// Not JSON.
    Parse,
    /// JSON, but not a JSON-RPC 2.0 request object with a string or number
    /// ID, a string method and object params. `id` is the request's ID if it
    /// could be read, else null.
    Invalid {
        /// The ID to answer to.
        id: RequestId,
        /// What is wrong.
        why: &'static str,
    },
}

fn valid_id(v: &Value) -> bool {
    v.is_string() || v.is_number()
}

/// Reads a request from a line. What is not a request is cleared: it may be
/// a malformed one that carries a key.
pub fn parse_request(line: &[u8]) -> Result<Request, BadRequest> {
    let mut read = Wiped::new(serde_json::from_slice(line).map_err(|_| BadRequest::Parse)?);
    let Value::Object(o) = &mut *read else {
        return Err(BadRequest::Invalid {
            id: Value::Null,
            why: "a request is a JSON object",
        });
    };
    let id = o
        .get("id")
        .filter(|v| valid_id(v))
        .cloned()
        .unwrap_or(Value::Null);
    let invalid = |why| BadRequest::Invalid {
        id: id.clone(),
        why,
    };
    if id.is_null() {
        return Err(invalid("a request has a string or number id"));
    }
    if o.get("jsonrpc") != Some(&json!("2.0")) {
        return Err(invalid("jsonrpc is \"2.0\""));
    }
    let Some(method) = o.get("method").and_then(Value::as_str).map(str::to_owned) else {
        return Err(invalid("method is a string"));
    };
    if o.get("params").is_some_and(|p| !p.is_object()) {
        return Err(invalid("params is an object"));
    }
    if o.keys()
        .any(|k| !matches!(k.as_str(), "jsonrpc" | "id" | "method" | "params"))
    {
        return Err(invalid("a request has only jsonrpc, id, method and params"));
    }
    let params = o
        .remove("params")
        .unwrap_or_else(|| Value::Object(Map::new()));
    Ok(Request { id, method, params })
}

/// A request line.
pub fn request(id: &RequestId, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

/// A success answer.
pub fn result(id: &RequestId, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// A refusal answer: error [`REFUSED`] with the refusal as data.
pub fn refusal(id: &RequestId, data: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": REFUSED, "message": "refused", "data": data}})
}

/// The answer to a line that is not JSON.
pub fn parse_error() -> Value {
    json!({"jsonrpc": "2.0", "id": null, "error": {"code": PARSE_ERROR, "message": "parse error"}})
}

/// A notification from the kernel.
pub fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

/// A message from the kernel, as a client reads it.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// The answer to a request.
    Result {
        /// The request's ID.
        id: RequestId,
        /// The result.
        result: Value,
    },
    /// An error answer.
    Error {
        /// The request's ID, or null.
        id: RequestId,
        /// The JSON-RPC error code.
        code: i64,
        /// The refusal object, if there is one.
        data: Option<Value>,
    },
    /// A notification.
    Notification {
        /// The method.
        method: String,
        /// The params.
        params: Value,
    },
}

/// Reads a message from the kernel. `None`: not a JSON-RPC 2.0 message.
pub fn parse_incoming(line: &[u8]) -> Option<Incoming> {
    let Value::Object(mut o) = serde_json::from_slice(line).ok()? else {
        return None;
    };
    if o.remove("jsonrpc")? != json!("2.0") {
        return None;
    }
    if let Some(Value::String(method)) = o.remove("method") {
        let params = o.remove("params").unwrap_or(Value::Null);
        return Some(Incoming::Notification { method, params });
    }
    let id = o.remove("id")?;
    if let Some(result) = o.remove("result") {
        return Some(Incoming::Result { id, result });
    }
    let Value::Object(mut e) = o.remove("error")? else {
        return None;
    };
    let code = e.remove("code")?.as_i64()?;
    Some(Incoming::Error {
        id,
        code,
        data: e.remove("data"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests() {
        let r =
            parse_request(br#"{"jsonrpc":"2.0","id":1,"method":"m","params":{"a":1}}"#).unwrap();
        assert_eq!(r.id, json!(1));
        assert_eq!(r.method, "m");
        let r = parse_request(br#"{"jsonrpc":"2.0","id":"x","method":"m"}"#).unwrap();
        assert_eq!(r.params, json!({}));
        assert_eq!(parse_request(b"not json"), Err(BadRequest::Parse));
        assert!(matches!(
            parse_request(br#"[{"jsonrpc":"2.0","id":1,"method":"m"}]"#),
            Err(BadRequest::Invalid {
                id: Value::Null,
                ..
            })
        ));
        assert!(matches!(
            parse_request(br#"{"jsonrpc":"2.0","id":7,"method":"m","params":[1]}"#),
            Err(BadRequest::Invalid { id, .. }) if id == json!(7)
        ));
        assert!(matches!(
            parse_request(br#"{"jsonrpc":"2.0","method":"m"}"#),
            Err(BadRequest::Invalid { .. })
        ));
        assert!(matches!(
            parse_request(br#"{"jsonrpc":"1.0","id":1,"method":"m"}"#),
            Err(BadRequest::Invalid { .. })
        ));
    }

    #[test]
    fn incoming() {
        let line = serde_json::to_vec(&refusal(&json!(3), json!({"code": "stale"}))).unwrap();
        assert_eq!(
            parse_incoming(&line),
            Some(Incoming::Error {
                id: json!(3),
                code: REFUSED,
                data: Some(json!({"code": "stale"}))
            })
        );
        let line = serde_json::to_vec(&notification("event.end", json!({}))).unwrap();
        assert!(matches!(
            parse_incoming(&line),
            Some(Incoming::Notification { .. })
        ));
    }
}
