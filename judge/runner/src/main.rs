//! `mitzo-judge`: run the judge's scenarios against a candidate.
//!
//! ```text
//! mitzo-judge run --candidate DIR --scenarios DIR --rows FILE [--allow-empty]
//! ```
//!
//! Exit status:
//!
//! | Code | Meaning |
//! |---|---|
//! | 0 | Conformant, or no scenarios and `--allow-empty` was given |
//! | 1 | Refused: a scenario failed, errored, was skipped or did not run |
//! | 2 | Usage error, or the row list or a scenario could not be loaded |
//! | 3 | No scenarios are defined and `--allow-empty` was not given |
//!
//! No adapter can drive a kernel candidate yet, so every defined scenario is
//! skipped and refuses the suite.

use std::path::PathBuf;
use std::process::ExitCode;

use mitzo_judge_runner::{NoCandidateAdapter, RowIds, Verdict, load_dir, run_suite};

const USAGE: &str =
    "usage: mitzo-judge run --candidate DIR --scenarios DIR --rows FILE [--allow-empty]";

#[derive(Debug)]
struct Args {
    candidate: PathBuf,
    scenarios: PathBuf,
    rows: PathBuf,
    allow_empty: bool,
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    if args.next().as_deref() != Some("run") {
        return Err("expected the subcommand 'run'".to_owned());
    }
    let (mut candidate, mut scenarios, mut rows, mut allow_empty) = (None, None, None, false);
    while let Some(arg) = args.next() {
        let slot = match arg.as_str() {
            "--allow-empty" => {
                allow_empty = true;
                continue;
            }
            "--candidate" => &mut candidate,
            "--scenarios" => &mut scenarios,
            "--rows" => &mut rows,
            other => return Err(format!("unknown argument '{other}'")),
        };
        if slot.is_some() {
            return Err(format!("{arg} given twice"));
        }
        let value = args.next().ok_or_else(|| format!("{arg} needs a value"))?;
        *slot = Some(PathBuf::from(value));
    }
    let required = |value: Option<PathBuf>, name: &str| value.ok_or(format!("{name} is required"));
    Ok(Args {
        candidate: required(candidate, "--candidate")?,
        scenarios: required(scenarios, "--scenarios")?,
        rows: required(rows, "--rows")?,
        allow_empty,
    })
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("judge: {message}\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    if !args.candidate.is_dir() {
        eprintln!(
            "judge: the candidate {} is not a directory",
            args.candidate.display()
        );
        return ExitCode::from(2);
    }
    let rows = match RowIds::load(&args.rows) {
        Ok(rows) => rows,
        Err(err) => {
            eprintln!("judge: {err}");
            return ExitCode::from(2);
        }
    };
    let scenarios = match load_dir(&args.scenarios, &rows) {
        Ok(scenarios) => scenarios,
        Err(errors) => {
            eprint!("judge: refusing to run: {errors}");
            return ExitCode::from(2);
        }
    };
    println!(
        "judge: {} scenario(s) loaded from {}; the row list has {} row(s)",
        scenarios.len(),
        args.scenarios.display(),
        rows.len()
    );

    let report = run_suite(&scenarios, &mut NoCandidateAdapter);
    for line in report.render().lines() {
        println!("judge: {line}");
    }

    match report.verdict() {
        Verdict::Conformant => {
            println!("judge: verdict: CONFORMANT");
            ExitCode::SUCCESS
        }
        Verdict::Refused => {
            println!("judge: verdict: REFUSED");
            ExitCode::from(1)
        }
        Verdict::NoScenarios if args.allow_empty => {
            println!(
                "judge: verdict: NOT CONFORMANCE. No scenarios are defined, so nothing about \
                 the candidate was checked. Passing only because --allow-empty was given."
            );
            ExitCode::SUCCESS
        }
        Verdict::NoScenarios => {
            println!(
                "judge: verdict: NOT CONFORMANCE. No scenarios are defined; refusing without \
                 --allow-empty."
            );
            ExitCode::from(3)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Args, String> {
        parse_args(args.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn parses_a_full_command() {
        let args = parse(&[
            "run",
            "--candidate",
            "c",
            "--rows",
            "r",
            "--scenarios",
            "s",
            "--allow-empty",
        ])
        .unwrap();
        assert_eq!(args.candidate, PathBuf::from("c"));
        assert_eq!(args.scenarios, PathBuf::from("s"));
        assert_eq!(args.rows, PathBuf::from("r"));
        assert!(args.allow_empty);
    }

    #[test]
    fn allow_empty_is_off_unless_given() {
        let args = parse(&["run", "--candidate", "c", "--rows", "r", "--scenarios", "s"]).unwrap();
        assert!(!args.allow_empty);
    }

    #[test]
    fn refuses_bad_usage() {
        for bad in [
            &[][..],
            &["check"],
            &["run", "--candidate", "c", "--rows", "r"],
            &["run", "--candidate"],
            &["run", "--candidate", "c", "--candidate", "d"],
            &["run", "--bogus"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }
}
