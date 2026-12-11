//! Whole lines: requests, notifications and responses in either direction.

use mitzo_protocol_support::redact::RedactedMap;
use mitzo_protocol_support::{DecodeError, Extra, WireMessage, parse_line};
use serde_json::{Map, Value};

use crate::client::{ClientNotification, ClientRequest};
use crate::jsonrpc::{ErrorResponse, RequestId, Response, Shape, classify, id_value, take};
use crate::methods::MethodUnion;
use crate::server::{ServerNotification, ServerRequest};

/// A request: an id, and a method with its params.
#[derive(Clone, PartialEq)]
pub struct Request<M> {
    pub id: RequestId,
    pub body: M,
    /// Members besides `id`, `method` and `params`.
    pub extra: Extra,
}

impl<M: MethodUnion> Request<M> {
    /// A request with no other members.
    pub fn new(id: impl Into<RequestId>, body: M) -> Self {
        Request {
            id: id.into(),
            body,
            extra: Extra::new(),
        }
    }

    fn from_map(mut map: Map<String, Value>) -> Result<Self, serde_json::Error> {
        let id = take::<RequestId>(&mut map, "id")?;
        let method = take::<String>(&mut map, "method")?;
        let params = map.remove("params");
        Ok(Request {
            id,
            body: M::from_parts(method, params)?,
            extra: map,
        })
    }

    fn to_value(&self) -> Value {
        let mut m = self.extra.clone();
        m.insert("id".into(), id_value(&self.id));
        m.insert("method".into(), Value::String(self.body.method().into()));
        if let Some(p) = self.body.params() {
            m.insert("params".into(), p);
        }
        Value::Object(m)
    }
}

/// A notification: a method with its params, and no answer.
#[derive(Clone, PartialEq)]
pub struct Notification<M> {
    pub body: M,
    /// Members besides `method` and `params`. Codex adds `emittedAtMs`.
    pub extra: Extra,
}

impl<M: MethodUnion> Notification<M> {
    /// A notification with no other members.
    pub fn new(body: M) -> Self {
        Notification {
            body,
            extra: Extra::new(),
        }
    }

    fn from_map(mut map: Map<String, Value>) -> Result<Self, serde_json::Error> {
        let method = take::<String>(&mut map, "method")?;
        let params = map.remove("params");
        Ok(Notification {
            body: M::from_parts(method, params)?,
            extra: map,
        })
    }

    fn to_value(&self) -> Value {
        let mut m = self.extra.clone();
        m.insert("method".into(), Value::String(self.body.method().into()));
        if let Some(p) = self.body.params() {
            m.insert("params".into(), p);
        }
        Value::Object(m)
    }
}

// `Debug` hides credentials: the bodies print their params redacted, and
// the envelope's extra members are redacted here.
impl<M: std::fmt::Debug> std::fmt::Debug for Request<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request")
            .field("id", &self.id)
            .field("body", &self.body)
            .field("extra", &RedactedMap(&self.extra))
            .finish()
    }
}

impl<M: std::fmt::Debug> std::fmt::Debug for Notification<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Notification")
            .field("body", &self.body)
            .field("extra", &RedactedMap(&self.extra))
            .finish()
    }
}

/// One line in one direction.
#[derive(Clone, Debug, PartialEq)]
pub enum Message<R, N> {
    Request(Request<R>),
    Notification(Notification<N>),
    Response(Response),
    Error(ErrorResponse),
}

/// A line Codex writes.
pub type ServerMessage = Message<ServerRequest, ServerNotification>;
/// A line the host writes.
pub type ClientMessage = Message<ClientRequest, ClientNotification>;

impl<R: MethodUnion, N: MethodUnion> Message<R, N> {
    /// The method of a request or notification.
    pub fn method(&self) -> Option<&str> {
        match self {
            Message::Request(r) => Some(r.body.method()),
            Message::Notification(n) => Some(n.body.method()),
            Message::Response(_) | Message::Error(_) => None,
        }
    }

    /// The message as JSON. Equal to the decoded line's JSON: every member
    /// survives, typed or in an `extra` map.
    pub fn to_value(&self) -> Value {
        match self {
            Message::Request(r) => r.to_value(),
            Message::Notification(n) => n.to_value(),
            Message::Response(r) => r.to_value(),
            Message::Error(e) => e.to_value(),
        }
    }

    /// The message as one line, without a terminator, members sorted by
    /// name.
    pub fn encode(&self) -> String {
        self.to_value().to_string()
    }

    fn decode(line: &str) -> Result<Self, DecodeError> {
        let v = parse_line(line)?;
        let shape = classify(&v, line)?;
        let Value::Object(map) = v else {
            unreachable!("classify accepts objects only")
        };
        let decoded = match &shape {
            Shape::Request(_) => Request::from_map(map).map(Message::Request),
            Shape::Notification(_) => Notification::from_map(map).map(Message::Notification),
            Shape::Response => Response::from_map(map).map(Message::Response),
            Shape::Error => ErrorResponse::from_map(map).map(Message::Error),
        };
        decoded.map_err(|e| DecodeError::body(shape.label(), e, line))
    }
}

/// Decodes one line Codex wrote. A trailing `\n` or `\r\n` is ignored.
///
/// `decode_server(line)?.to_value()` equals the line parsed as JSON.
pub fn decode_server(line: &str) -> Result<ServerMessage, DecodeError> {
    ServerMessage::decode(line)
}

/// Decodes one line a host wrote.
pub fn decode_client(line: &str) -> Result<ClientMessage, DecodeError> {
    ClientMessage::decode(line)
}

impl WireMessage for ClientMessage {
    fn encode(&self) -> String {
        Message::encode(self)
    }

    fn decode(line: &str) -> Result<Self, DecodeError> {
        decode_client(line)
    }
}

impl WireMessage for ServerMessage {
    fn encode(&self) -> String {
        Message::encode(self)
    }

    fn decode(line: &str) -> Result<Self, DecodeError> {
        decode_server(line)
    }
}

impl<R: MethodUnion, N: MethodUnion> From<Request<R>> for Message<R, N> {
    fn from(r: Request<R>) -> Self {
        Message::Request(r)
    }
}

impl<R: MethodUnion, N: MethodUnion> From<Notification<N>> for Message<R, N> {
    fn from(n: Notification<N>) -> Self {
        Message::Notification(n)
    }
}

impl<R, N> From<Response> for Message<R, N> {
    fn from(r: Response) -> Self {
        Message::Response(r)
    }
}

impl<R, N> From<ErrorResponse> for Message<R, N> {
    fn from(e: ErrorResponse) -> Self {
        Message::Error(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::TurnStartParams;
    use crate::thread::UserInput;
    use mitzo_protocol_support::DecodeStage;
    use serde_json::json;

    #[test]
    fn stages_are_named() {
        let stage = |l: &str| decode_server(l).unwrap_err().stage;
        assert_eq!(stage(""), DecodeStage::Line);
        assert_eq!(stage("{"), DecodeStage::Json);
        assert_eq!(stage("[]"), DecodeStage::Envelope);
        assert_eq!(stage(r#"{"id":1}"#), DecodeStage::Envelope);
        assert_eq!(
            stage(r#"{"method":"turn/completed","params":{}}"#),
            DecodeStage::Body {
                message_type: "turn/completed".into()
            }
        );
        assert_eq!(
            stage(r#"{"id":{},"result":{}}"#),
            DecodeStage::Body {
                message_type: "response".into()
            }
        );
    }

    #[test]
    fn methods_are_typed_named_or_unknown() {
        let n = |m: &str| match decode_server(&json!({"method": m, "params": {"a": 1}}).to_string())
            .unwrap()
        {
            Message::Notification(n) => n.body,
            other => panic!("{other:?}"),
        };
        assert!(matches!(
            n("account/rateLimits/updated"),
            ServerNotification::Named { .. }
        ));
        assert!(matches!(
            n("from/the/future"),
            ServerNotification::Unknown { .. }
        ));
        // A client method is not a server notification.
        assert!(matches!(
            n("turn/start"),
            ServerNotification::Unknown { .. }
        ));
    }

    #[test]
    fn a_typed_request_passes_the_line_check() {
        let m: ClientMessage = Request::new(
            7,
            ClientRequest::TurnStart(TurnStartParams::new("t", vec![UserInput::text("hi")])),
        )
        .into();
        let line = m.checked_line().unwrap();
        assert_eq!(
            line,
            r#"{"id":7,"method":"turn/start","params":{"input":[{"text":"hi","type":"text"}],"threadId":"t"}}"#
        );
    }

    #[test]
    fn a_refusal_is_a_client_line() {
        let m: ClientMessage = ErrorResponse::refuse(RequestId::Integer(3), "no").into();
        assert_eq!(
            m.checked_line().unwrap(),
            r#"{"error":{"code":-32000,"message":"no"},"id":3}"#
        );
    }
}
