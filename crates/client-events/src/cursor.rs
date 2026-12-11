//! Positions in the log, and the cursor that carries one on the wire.
//!
//! A durable step is one journal record, and one step can hold several
//! events (section 3.10). So an event's position is the step's journal
//! sequence number and the event's index inside the step. Sequence numbers
//! continue across log generations, so a cursor from an older generation
//! still orders correctly.
//!
//! On the wire a cursor is the string `c1.<seq>.<index>`, both decimal with
//! no leading zeros. A client should treat it as a token: store it, send it
//! back, compare two only for equality.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::ids::InvalidValue;

/// An event's place in the log. Ordered: every event a reader is given after
/// a position has a greater one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Position {
    /// The journal sequence number of the step.
    pub seq: u64,
    /// The event's index within its step.
    pub index: u32,
}

impl Position {
    /// Before the first event of the log. Reading after it reads everything.
    /// No event has this position: journal sequence numbers start at 1.
    pub const START: Position = Position { seq: 0, index: 0 };

    /// Builds a position.
    pub const fn new(seq: u64, index: u32) -> Self {
        Self { seq, index }
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "c1.{}.{}", self.seq, self.index)
    }
}

fn decimal<T: FromStr>(s: &str) -> Option<T> {
    let canonical =
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'));
    if canonical { s.parse().ok() } else { None }
}

impl FromStr for Position {
    type Err = InvalidValue;

    fn from_str(s: &str) -> Result<Self, InvalidValue> {
        const BAD: InvalidValue = InvalidValue {
            what: "cursor",
            rule: "must be 'c1.<seq>.<index>' in canonical decimal",
        };
        let rest = s.strip_prefix("c1.").ok_or(BAD)?;
        let (seq, index) = rest.split_once('.').ok_or(BAD)?;
        Ok(Position {
            seq: decimal(seq).ok_or(BAD)?,
            index: decimal(index).ok_or(BAD)?,
        })
    }
}

impl TryFrom<String> for Position {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        s.parse()
    }
}

impl From<Position> for String {
    fn from(p: Position) -> String {
        p.to_string()
    }
}

/// Where a read or a subscription starts.
///
/// On the wire: `"start"`, `"head"`, or a cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum After {
    /// From the first event of the log.
    Start,
    /// From the log's current head: only events appended from now on.
    Head,
    /// After this event.
    Cursor(Position),
}

impl TryFrom<String> for After {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        match s.as_str() {
            "start" => Ok(After::Start),
            "head" => Ok(After::Head),
            _ => s.parse().map(After::Cursor),
        }
    }
}

impl From<After> for String {
    fn from(a: After) -> String {
        match a {
            After::Start => "start".to_owned(),
            After::Head => "head".to_owned(),
            After::Cursor(p) => p.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_round_trips() {
        let p = Position::new(42, 3);
        assert_eq!(p.to_string(), "c1.42.3");
        assert_eq!("c1.42.3".parse::<Position>().unwrap(), p);
        assert_eq!("c1.0.0".parse::<Position>().unwrap(), Position::START);
        let max = Position::new(u64::MAX, u32::MAX);
        assert_eq!(max.to_string().parse::<Position>().unwrap(), max);
    }

    #[test]
    fn cursor_refuses_non_canonical_forms() {
        for bad in [
            "",
            "c1.",
            "c1.1",
            "c1.01.0",
            "c1.1.00",
            "c2.1.0",
            "c1.-1.0",
            "c1.1.0.0",
            "c1.+1.0",
            "c1.1.4294967296",
        ] {
            assert!(bad.parse::<Position>().is_err(), "{bad}");
        }
    }

    #[test]
    fn positions_order_by_seq_then_index() {
        assert!(Position::new(1, 9) < Position::new(2, 0));
        assert!(Position::new(2, 0) < Position::new(2, 1));
        assert!(Position::START < Position::new(1, 0));
    }

    #[test]
    fn after_round_trips() {
        for s in ["start", "head", "c1.7.0"] {
            let a: After = serde_json::from_value(serde_json::json!(s)).unwrap();
            assert_eq!(serde_json::to_value(a).unwrap(), serde_json::json!(s));
        }
        assert!(serde_json::from_value::<After>(serde_json::json!("now")).is_err());
    }
}
