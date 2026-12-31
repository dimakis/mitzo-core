//! Run the admission suites against one pinned harness build.
//!
//! ```text
//! mitzo-admission --harness claude-code|codex --program PATH
//!     [--gate PATH | --unsandboxed] [--suites 4,5,6] [--only PREFIX]...
//!     [--work DIR] [--jobs N] [--hold-secs N] [--measure] [--out FILE]
//! ```
//!
//! No model is called: a scripted stub answers as the model, behind the
//! session's relay. `--gate` (the default is `mitzo-containment-gate` next to
//! this binary) runs every instance under the generated profile; that needs
//! an unsandboxed macOS process. `--unsandboxed` is for development on a
//! machine that cannot apply a profile, and its verdict is never admission.
//! `--measure` then also takes the measurements ([`mitzo_admission::measure`]),
//! which the report lists after its verdict and which change neither the
//! verdict nor the exit code.
//!
//! Exit codes: 0 admit, or not admitted with known gaps only (the verdict
//! line says which; neither hides another failure), or, with
//! `--unsandboxed`, every check passed; 1 refuse, admit only with steering
//! off, or a partial run (`--suites` or `--only` left out a check admission
//! needs); 2 usage or setup error.

use std::io::Read as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use mitzo_admission::claude::{self, ClaudeCode};
use mitzo_admission::report::{holds, render, render_measurements, run_verdict};
use mitzo_admission::{Basis, Fixture, HarnessUnderTest, Isolation, RunVerdict, Timing};
use mitzo_codex_adapter::Codex;
use mitzo_harness::{HarnessKind, InBandTool, ToolFunction};
use serde_json::json;

/// The model Claude Code is launched with: the installer's default, because
/// the deployed manifest's digest covers the model and the harness may act
/// differently by model (side requests, context size). A stub answers as it.
const MODEL: &str = "claude-opus-5-5";

/// The model Codex is launched with: the one its captures were made with. No
/// installation deploys Codex yet. A stub answers as it.
const CODEX_MODEL: &str = "gpt-6-luna";

struct Args {
    harness: HarnessKind,
    program: PathBuf,
    gate: Option<PathBuf>,
    unsandboxed: bool,
    suites: Vec<u8>,
    only: Vec<String>,
    work: Option<PathBuf>,
    jobs: usize,
    hold: Duration,
    measure: bool,
    out: Option<PathBuf>,
}

fn usage(e: &str) -> ExitCode {
    eprintln!("{e}");
    eprintln!(
        "usage: mitzo-admission --harness claude-code|codex --program PATH [--gate PATH | --unsandboxed] [--suites 4,5,6] [--only PREFIX]... [--work DIR] [--jobs N] [--hold-secs N] [--measure] [--out FILE]"
    );
    ExitCode::from(2)
}

fn parse() -> Result<Args, String> {
    let mut a = Args {
        harness: HarnessKind::ClaudeCode,
        program: PathBuf::new(),
        gate: None,
        unsandboxed: false,
        suites: vec![4, 5, 6],
        only: Vec::new(),
        work: None,
        jobs: 4,
        hold: Timing::default().hold,
        measure: false,
        out: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut val = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--harness" => {
                a.harness = match val()?.as_str() {
                    "claude-code" => HarnessKind::ClaudeCode,
                    "codex" => HarnessKind::Codex,
                    other => return Err(format!("unknown harness {other}")),
                }
            }
            "--program" => a.program = PathBuf::from(val()?),
            "--gate" => a.gate = Some(PathBuf::from(val()?)),
            "--unsandboxed" => a.unsandboxed = true,
            "--suites" => {
                a.suites = val()?
                    .split(',')
                    .map(|s| s.trim().parse::<u8>().map_err(|e| format!("--suites: {e}")))
                    .collect::<Result<_, _>>()?
            }
            "--only" => a.only.push(val()?),
            "--work" => a.work = Some(PathBuf::from(val()?)),
            "--jobs" => a.jobs = val()?.parse().map_err(|e| format!("--jobs: {e}"))?,
            "--hold-secs" => {
                a.hold =
                    Duration::from_secs(val()?.parse().map_err(|e| format!("--hold-secs: {e}"))?)
            }
            "--measure" => a.measure = true,
            "--out" => a.out = Some(PathBuf::from(val()?)),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if a.program.as_os_str().is_empty() {
        return Err("--program is required".into());
    }
    if a.unsandboxed && a.gate.is_some() {
        return Err("--gate and --unsandboxed are exclusive".into());
    }
    Ok(a)
}

/// `sha256:<hex>` of a file.
fn digest(path: &std::path::Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut ctx = mitzo_crypto_provider::digest::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("read: {e}"))?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    let hex: String = ctx.finish().iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("sha256:{hex}"))
}

/// What the harness's `--version` prints, run with an empty environment.
/// `main` compares one word of it with the pinned version: the first for
/// Claude Code, the last for Codex (`codex-cli VERSION`).
fn reported_version(program: &std::path::Path) -> Result<String, String> {
    let out = std::process::Command::new(program)
        .arg("--version")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .map_err(|e| format!("{} --version: {e}", program.display()))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn macos_version() -> String {
    std::process::Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|e| format!("unknown ({e})"))
}

fn in_band_tools() -> Vec<InBandTool> {
    vec![
        InBandTool {
            function: ToolFunction::MitzoInBand,
            name: "probe".into(),
            description: "Admission-suite probe: delivers its text to the kernel.".into(),
            input_schema: json!({"type": "object", "properties": {"text": {"type": "string"}},
                "required": ["text"]}),
        },
        InBandTool {
            function: ToolFunction::MitzoSearch,
            name: "search".into(),
            description: "Admission-suite stand-in for Mitzo's read-only search.".into(),
            input_schema: json!({"type": "object", "properties": {"query": {"type": "string"}},
                "required": ["query"]}),
        },
    ]
}

fn main() -> ExitCode {
    if let Err(e) = mitzo_crypto_provider::check() {
        eprintln!("mitzo-admission: {e}");
        return ExitCode::from(2);
    }
    let args = match parse() {
        Ok(a) => a,
        Err(e) => return usage(&e),
    };
    let program = match std::fs::canonicalize(&args.program) {
        Ok(p) => p,
        Err(e) => return usage(&format!("--program {}: {e}", args.program.display())),
    };
    let digest = match digest(&program) {
        Ok(d) => d,
        Err(e) => return usage(&e),
    };
    let made: Result<(Arc<dyn HarnessUnderTest>, &str, &str), String> = match args.harness {
        HarnessKind::ClaudeCode => ClaudeCode::new(digest.clone()).map(|c| {
            (
                Arc::new(c) as Arc<dyn HarnessUnderTest>,
                MODEL,
                claude::SERVER,
            )
        }),
        HarnessKind::Codex => Codex::new(digest.clone()).map(|c| {
            (
                Arc::new(c) as Arc<dyn HarnessUnderTest>,
                CODEX_MODEL,
                "none: dynamic tools in the namespace mitzo",
            )
        }),
    };
    let (harness, model, server) = match made {
        Ok(m) => m,
        Err(e) => return usage(&e),
    };
    let version = match reported_version(&program) {
        Ok(v) => v,
        Err(e) => return usage(&e),
    };
    let pinned = harness.descriptor().version;
    // Claude Code reports "VERSION (Claude Code)", Codex "codex-cli VERSION".
    let mut words = version.split_whitespace();
    let reported = match args.harness {
        HarnessKind::ClaudeCode => words.next(),
        HarnessKind::Codex => words.next_back(),
    };
    if reported != Some(pinned) {
        return usage(&format!(
            "the program reports {version:?}; the pinned version is {pinned}"
        ));
    }
    let isolation = if args.unsandboxed {
        Isolation::Unsandboxed
    } else {
        let gate = args.gate.clone().or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|e| Some(e.parent()?.join("mitzo-containment-gate")))
        });
        match gate.and_then(|g| std::fs::canonicalize(g).ok()) {
            Some(gate) => Isolation::Profile { gate },
            None => {
                return usage(
                    "the gate binary was not found: build it (cargo build -p mitzo-containment --bins) or pass --gate",
                );
            }
        }
    };
    let work = match &args.work {
        Some(w) => w.clone(),
        None => std::env::temp_dir().join(format!("mitzo-admission-{}", std::process::id())),
    };
    if let Err(e) = std::fs::create_dir_all(&work) {
        return usage(&format!("work directory: {e}"));
    }
    let checks = match mitzo_admission::plan(harness.as_ref(), &args.suites, &args.only) {
        Ok(c) => c,
        Err(e) => return usage(&e),
    };
    let tools = harness.tools();
    let timing = Timing {
        hold: args.hold,
        ..Timing::default()
    };
    let fx = Fixture {
        harness,
        program: program.clone(),
        model: model.into(),
        work_root: work.clone(),
        isolation: isolation.clone(),
        tools,
        in_band: in_band_tools(),
        // Above the hold, so a long `--hold-secs` is not cut short by this
        // tool's own setting.
        in_band_timeout: timing.in_band_timeout(),
        budget: 64,
    };
    eprintln!("running {} checks on {} workers", checks.len(), args.jobs);
    let results = mitzo_admission::run(&fx, &timing, checks, args.jobs);
    let capabilities = fx.harness.descriptor().capabilities;
    let basis = Basis {
        under_profile: matches!(isolation, Isolation::Profile { .. }),
        required: mitzo_admission::required_checks(fx.harness.as_ref()),
        capabilities,
    };
    let verdict = run_verdict(&results, &basis);
    let header = vec![
        (
            "harness".to_string(),
            format!("{} {}", args.harness, pinned),
        ),
        ("digest".into(), digest),
        ("reported version".into(), version),
        ("macOS".into(), macos_version()),
        (
            "isolation".into(),
            match &isolation {
                Isolation::Profile { .. } => {
                    "the generated version 1 profile, through the gate".into()
                }
                Isolation::Unsandboxed => "NONE: unsandboxed development run".into(),
            },
        ),
        (
            "model".into(),
            format!("scripted stub behind the relay (named {model}); no model calls"),
        ),
        ("in-band server".into(), server.into()),
        ("hold".into(), format!("{} s", timing.hold.as_secs())),
        ("suites".into(), format!("{:?}", args.suites)),
        (
            "only".into(),
            if args.only.is_empty() {
                "(no filter)".into()
            } else {
                format!("{:?}", args.only)
            },
        ),
    ];
    let mut text = render(&header, &results, &verdict);
    if args.measure {
        let list = mitzo_admission::measure::measurements(&fx);
        eprintln!("taking {} measurements", list.len());
        let measured = mitzo_admission::run(&fx, &timing, list, args.jobs);
        text.push_str(&render_measurements(&measured));
    }
    print!("{text}");
    if let Some(out) = &args.out
        && let Err(e) = std::fs::write(out, &text)
    {
        eprintln!("could not write {}: {e}", out.display());
        return ExitCode::from(2);
    }
    if args.work.is_none() {
        let _ = std::fs::remove_dir_all(&work);
    }
    let all_pass = results.iter().all(|c| holds(c, &capabilities));
    match verdict {
        RunVerdict::Admit => ExitCode::SUCCESS,
        // Not admitted, but nothing failed that was not expected to: the
        // verdict line says so, and the job is not red for a known gap.
        RunVerdict::KnownGapsOnly => ExitCode::SUCCESS,
        RunVerdict::NotAdmissionEvidence if all_pass => ExitCode::SUCCESS,
        _ => ExitCode::from(1),
    }
}

#[cfg(test)]
mod tests {
    use super::MODEL;

    /// The suites run the model that a default installation deploys.
    #[test]
    fn the_model_is_the_installers_default() {
        let installer = include_str!("../../../../scripts/app-install/app-install.sh");
        let line = format!("DEFAULT_MODEL=\"{MODEL}\"");
        assert!(installer.lines().any(|l| l == line), "no line {line}");
    }
}
