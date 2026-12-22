//! The argument of `flow_report` (`schemas/flows/v1/report.schema.json`).
//! This checks a report's shape only. Binding it to its calling session,
//! turn and active execution is the runner's (docs/flows.md section 6.3).

use serde_json::{Map, Value};

use crate::lists::{ReportKind, Verdict};
use crate::{field_index, field_key};

/// A report that fits its schema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Report {
    Plan {
        execution: String,
        base: String,
        plan: String,
        options: Vec<(String, String)>,
    },
    ReviewVerdict {
        execution: String,
        head: String,
        verdict: Verdict,
        findings: Vec<Finding>,
    },
    Done {
        execution: String,
        repository: String,
        number: u64,
        head: String,
        summary: Option<String>,
    },
}

impl Report {
    pub fn kind(&self) -> ReportKind {
        match self {
            Report::Plan { .. } => ReportKind::Plan,
            Report::ReviewVerdict { .. } => ReportKind::ReviewVerdict,
            Report::Done { .. } => ReportKind::Done,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub blocking: bool,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub text: String,
}

/// Why a report does not fit its schema, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportError {
    pub field: String,
    pub message: String,
}

fn err<T>(field: &str, message: impl Into<String>) -> Result<T, ReportError> {
    Err(ReportError {
        field: field.to_owned(),
        message: message.into(),
    })
}

/// `<run>/<step>/e<n>/r<n>/g<n>/a<n>`, attempt from 1.
pub fn is_execution_id(s: &str) -> bool {
    let parts: Vec<&str> = s.split('/').collect();
    let [run, step, e, r, g, a] = parts.as_slice() else {
        return false;
    };
    let run_ok = {
        let mut c = run.chars();
        matches!(c.next(), Some(f) if f.is_ascii_alphanumeric())
            && run.len() <= 64
            && c.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    let count = |p: &str, prefix: char, min: u64| {
        p.strip_prefix(prefix).is_some_and(|n| {
            !n.is_empty()
                && n.len() <= 9
                && n.chars().all(|c| c.is_ascii_digit())
                && (n == "0" || !n.starts_with('0'))
                && n.parse::<u64>().is_ok_and(|v| v >= min)
        })
    };
    run_ok
        && crate::parse::is_local_name(step)
        && count(e, 'e', 0)
        && count(r, 'r', 0)
        && count(g, 'g', 0)
        && count(a, 'a', 1)
}

/// A full commit ID: 40 or 64 lower-case hex digits.
pub fn is_commit(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

fn is_repository(s: &str) -> bool {
    let Some((owner, name)) = s.split_once('/') else {
        return false;
    };
    let mut o = owner.chars();
    matches!(o.next(), Some(f) if f.is_ascii_alphanumeric())
        && owner.len() <= 39
        && o.all(|c| c.is_ascii_alphanumeric() || c == '-')
        && (1..=100).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

struct Obj<'a> {
    path: &'a str,
    map: &'a Map<String, Value>,
}

impl<'a> Obj<'a> {
    fn new(v: &'a Value, path: &'a str, allowed: &[&str]) -> Result<Self, ReportError> {
        let Some(map) = v.as_object() else {
            return err(path, "must be an object");
        };
        if let Some(k) = map.keys().find(|k| !allowed.contains(&k.as_str())) {
            return err(&field_key(path, k), format!("unknown member `{k}`"));
        }
        Ok(Obj { path, map })
    }

    fn field(&self, k: &str) -> String {
        field_key(self.path, k)
    }

    fn get(&self, k: &str) -> Result<&'a Value, ReportError> {
        match self.map.get(k) {
            Some(v) => Ok(v),
            None => err(&self.field(k), "required"),
        }
    }

    fn string(&self, k: &str, min: usize, max: usize) -> Result<String, ReportError> {
        let v = self.get(k)?;
        match v.as_str() {
            Some(s) if (min..=max).contains(&s.chars().count()) => Ok(s.to_owned()),
            Some(_) => err(&self.field(k), format!("must be {min} to {max} characters")),
            None => err(&self.field(k), "must be a string"),
        }
    }

    fn checked(&self, k: &str, ok: fn(&str) -> bool, what: &str) -> Result<String, ReportError> {
        let s = self.string(k, 1, 200)?;
        if ok(&s) {
            Ok(s)
        } else {
            err(&self.field(k), format!("is not {what}"))
        }
    }

    fn int(&self, k: &str, min: u64) -> Result<u64, ReportError> {
        match self.get(k)?.as_u64() {
            Some(n) if n >= min => Ok(n),
            _ => err(
                &self.field(k),
                format!("must be an integer of at least {min}"),
            ),
        }
    }

    fn array(&self, k: &str, min: usize, max: usize) -> Result<&'a Vec<Value>, ReportError> {
        match self.get(k)?.as_array() {
            Some(a) if (min..=max).contains(&a.len()) => Ok(a),
            Some(_) => err(&self.field(k), format!("must have {min} to {max} members")),
            None => err(&self.field(k), "must be an array"),
        }
    }
}

/// Checks a report against `report.schema.json`.
pub fn parse_report(v: &Value) -> Result<Report, ReportError> {
    let kind = v
        .get("report")
        .and_then(Value::as_str)
        .and_then(ReportKind::parse);
    let Some(kind) = kind else {
        return err("report", "must be plan, review_verdict or done");
    };
    match kind {
        ReportKind::Plan => {
            let o = Obj::new(v, "", &["report", "execution", "base", "plan", "options"])?;
            let execution = o.checked("execution", is_execution_id, "an execution ID")?;
            let base = o.checked("base", is_commit, "a full commit ID")?;
            let plan = o.string("plan", 1, 128_000)?;
            let mut options = Vec::new();
            if o.map.contains_key("options") {
                let p = o.field("options");
                for (i, m) in o.array("options", 2, 10)?.iter().enumerate() {
                    let ip = field_index(&p, i);
                    let opt = Obj::new(m, &ip, &["id", "label"])?;
                    let id = opt.checked("id", crate::parse::is_local_name, "a name")?;
                    let label = opt.string("label", 1, 240)?;
                    // The owner's answer names one option: IDs are unique.
                    if options.iter().any(|(seen, _)| *seen == id) {
                        return err(&opt.field("id"), format!("repeats option `{id}`"));
                    }
                    options.push((id, label));
                }
            }
            Ok(Report::Plan {
                execution,
                base,
                plan,
                options,
            })
        }
        ReportKind::ReviewVerdict => {
            let o = Obj::new(
                v,
                "",
                &["report", "execution", "head", "verdict", "findings"],
            )?;
            let execution = o.checked("execution", is_execution_id, "an execution ID")?;
            let head = o.checked("head", is_commit, "a full commit ID")?;
            let verdict = match o.get("verdict")?.as_str().and_then(Verdict::parse) {
                Some(v) => v,
                None => return err("verdict", "must be approve or changes"),
            };
            let min = usize::from(verdict == Verdict::Changes);
            let p = o.field("findings");
            let mut findings = Vec::new();
            for (i, m) in o.array("findings", min, 200)?.iter().enumerate() {
                let ip = field_index(&p, i);
                let f = Obj::new(m, &ip, &["severity", "path", "line", "text"])?;
                let blocking = match f.get("severity")?.as_str() {
                    Some("blocking") => true,
                    Some("other") => false,
                    _ => return err(&f.field("severity"), "must be blocking or other"),
                };
                let path = match f.map.contains_key("path") {
                    true => Some(f.string("path", 1, 1024)?),
                    false => None,
                };
                let line = match f.map.contains_key("line") {
                    true if path.is_none() => return err(&f.field("path"), "required with line"),
                    true => Some(f.int("line", 1)?),
                    false => None,
                };
                let text = f.string("text", 1, 4000)?;
                findings.push(Finding {
                    blocking,
                    path,
                    line,
                    text,
                });
            }
            Ok(Report::ReviewVerdict {
                execution,
                head,
                verdict,
                findings,
            })
        }
        ReportKind::Done => {
            let o = Obj::new(
                v,
                "",
                &["report", "execution", "pull_request", "head", "summary"],
            )?;
            let execution = o.checked("execution", is_execution_id, "an execution ID")?;
            let pp = o.field("pull_request");
            let pr = Obj::new(o.get("pull_request")?, &pp, &["repository", "number"])?;
            let repository = pr.checked("repository", is_repository, "owner/name")?;
            let number = pr.int("number", 1)?;
            let head = o.checked("head", is_commit, "a full commit ID")?;
            let summary = match o.map.contains_key("summary") {
                true => Some(o.string("summary", 0, 4000)?),
                false => None,
            };
            Ok(Report::Done {
                execution,
                repository,
                number,
                head,
                summary,
            })
        }
    }
}
