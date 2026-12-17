//! Positions in the log, and the cursor that carries one on the wire.
//!
//! A durable step is one journal record, and one step can hold several
//! events (section 3.10). So an event's position is the step's journal
//! sequence number and the event's index inside the step. Sequence numbers
//! continue across log generations, so a cursor from an older generation
//! still orders correctly.
//!
//! On the wire a position is the string `c1.<seq>.<index>`, both decimal
//! with no leading zeros. A [`Cursor`] is a position or `start`, before the
//! first event; it is what a read returns as `next` and `head`, and what a
//! subscription resumes after. `start` is its own token because any
//! position, `c1.0.0` included, may be a real event. A client should treat
//! cursors as tokens: store them, send them back, compare two only for
//! equality.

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

/// A place to read after: before the first event, or after an event.
/// Ordered: `Start` comes before every position.
///
/// On the wire: `"start"` or a position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Cursor {
    /// Before the first event of the log.
    Start,
    /// After this event.
    At(Position),
}

impl From<Position> for Cursor {
    fn from(p: Position) -> Self {
        Cursor::At(p)
    }
}

impl fmt::Display for Cursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Cursor::Start => f.write_str("start"),
            Cursor::At(p) => p.fmt(f),
        }
    }
}

impl TryFrom<String> for Cursor {
    type Error = InvalidValue;
    fn try_from(s: String) -> Result<Self, InvalidValue> {
        if s == "start" {
            Ok(Cursor::Start)
        } else {
            s.parse().map(Cursor::At)
        }
    }
}

impl From<Cursor> for String {
    fn from(c: Cursor) -> String {
        c.to_string()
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

impl From<Cursor> for After {
    /// Read or subscribe after a cursor the kernel returned.
    fn from(c: Cursor) -> Self {
        match c {
            Cursor::Start => After::Start,
            Cursor::At(p) => After::Cursor(p),
        }
    }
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
        assert_eq!("c1.0.0".parse::<Position>().unwrap(), Position::new(0, 0));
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
    }

    #[test]
    fn start_is_before_every_position_including_zero() {
        assert!(Cursor::Start < Cursor::At(Position::new(0, 0)));
        assert!(Cursor::At(Position::new(0, 0)) < Cursor::At(Position::new(0, 1)));
        for s in ["start", "c1.0.0", "c1.9.2"] {
            let c: Cursor = serde_json::from_value(serde_json::json!(s)).unwrap();
            assert_eq!(serde_json::to_value(c).unwrap(), serde_json::json!(s));
        }
        assert!(serde_json::from_value::<Cursor>(serde_json::json!("head")).is_err());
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
