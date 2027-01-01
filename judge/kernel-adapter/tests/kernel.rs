//! The real kernel against the scenarios: every one of a family that runs
//! passes or stops exactly as `states.toml` says, and every kernel with a
//! planted bug is caught.
//!
//! The kernel is built here from the sources beside the judge, as another
//! process. Run with `--nocapture` to see the list of families and their
//! state.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::Instant;
use std::{fs, io};

use mitzo_judge_kernel::{Finding, KernelAdapter, SeamCommand, States};
use mitzo_judge_runner::{PlantedBug, RowIds, Scenario, check_planted, load_dir, run_suite};
use serde::Deserialize;

/// One build at a time, so that the tests are not heavier than one build.
static BUILD: Mutex<()> = Mutex::new(());

/// Say it even when the test passes: `cargo test` shows what a passing test
/// prints only to whom asks for it, and what is found here is for everyone.
fn say(text: &str) {
    let _ = writeln!(io::stderr(), "{text}");
}

fn judge_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("judge/")
        .to_owned()
}

fn repository() -> PathBuf {
    judge_dir().parent().expect("the repository").to_owned()
}

fn scenarios() -> Vec<Scenario> {
    let model = judge_dir().join("reference-model");
    let rows = RowIds::load(&model.join("table-rows.txt")).expect("the row list loads");
    load_dir(&model.join("scenarios"), &rows).unwrap_or_else(|errors| panic!("{errors}"))
}

fn states(scenarios: &[Scenario]) -> States {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("states.toml");
    let text = fs::read_to_string(path).expect("states.toml reads");
    States::parse(&text, scenarios).unwrap_or_else(|why| panic!("states.toml:\n{why}"))
}

/// Build the kernel's seam from the sources at `root`, and keep the binary at
/// `to`. `own_target` is for a copy of the sources: cargo would take what it
/// built from another copy in the same target directory for this one's.
fn build(root: &Path, own_target: Option<&Path>, to: &Path) -> Result<(), String> {
    let _one = BUILD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let target = own_target.map_or_else(|| repository().join("target"), Path::to_owned);
    let mut cargo = Command::new("cargo");
    cargo
        .args(["build", "--locked", "--package", "mitzo-kernel-seam"])
        .arg("--target-dir")
        .arg(&target)
        .current_dir(root);
    if own_target.is_some() {
        // Built again and again with small changes, and never debugged.
        cargo
            .env("CARGO_INCREMENTAL", "1")
            .env("CARGO_PROFILE_DEV_DEBUG", "0");
    }
    // The kernel's own toolchain and settings, not those of this test's
    // package. What the caller set for every build, such as RUSTFLAGS, stays.
    for (key, _) in std::env::vars_os() {
        let text = key.to_string_lossy();
        let of_this_package = [
            "CARGO_PKG_",
            "CARGO_MANIFEST_",
            "CARGO_CRATE_",
            "CARGO_BIN_",
        ];
        if text == "RUSTUP_TOOLCHAIN" || of_this_package.iter().any(|p| text.starts_with(p)) {
            cargo.env_remove(&key);
        }
    }
    let begun = Instant::now();
    let out = cargo.output().map_err(|e| format!("cargo: {e}"))?;
    say(&format!("built in {} s", begun.elapsed().as_secs()));
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let built = target.join("debug").join("mitzo-kernel-seam");
    fs::copy(&built, to)
        .map(|_| ())
        .map_err(|e| format!("{}: {e}", built.display()))
}

fn scratch() -> tempfile::TempDir {
    tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("a scratch directory")
}

fn adapter(name: &str, binary: &Path) -> KernelAdapter {
    KernelAdapter::new(name, SeamCommand::new(binary))
}

#[test]
fn the_kernel_passes_every_scenario_that_is_not_listed() {
    let scenarios = scenarios();
    let states = states(&scenarios);
    let scratch = scratch();
    let binary = scratch.path().join("kernel");
    build(&repository(), None, &binary)
        .unwrap_or_else(|why| panic!("the kernel does not build:\n{why}"));

    let run: Vec<Scenario> = scenarios
        .iter()
        .filter(|s| states.runs(&s.id))
        .cloned()
        .collect();
    assert!(!run.is_empty(), "no family runs");
    // Each scenario has a kernel process of its own, so they run side by side.
    let found: BTreeMap<String, Finding> = std::thread::scope(|scope| {
        let parts: Vec<_> = run
            .chunks(run.len().div_ceil(4))
            .map(|part| {
                let (states, binary) = (&states, &binary);
                scope.spawn(move || {
                    states.judge_all(&run_suite(part, &mut adapter("the kernel", binary)))
                })
            })
            .collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().expect("no part panics"))
            .collect()
    });
    assert_eq!(found.len(), run.len(), "a scenario gave no result");

    say(&states.render(&scenarios, &found));
    let mut failures = Vec::new();
    for (id, finding) in &found {
        match finding {
            Finding::Passes | Finding::AsListed(_) => {}
            Finding::PassesNow => say(&format!("states.toml is behind: {id} passes now")),
            Finding::Further(what) => say(&format!("states.toml is behind: {id}: {what}")),
            Finding::Fails(why) => failures.push(format!("{id}: {why}")),
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// A kernel that is wrong in one known way: an exact change to its source.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plant {
    format: u32,
    id: String,
    /// What is wrong with it, and which rule that breaks.
    title: String,
    file: PathBuf,
    find: String,
    replace: String,
    caught_by: Vec<String>,
}

fn plants() -> Vec<Plant> {
    let mut plants = Vec::new();
    for entry in fs::read_dir(judge_dir().join("planted-bugs")).expect("planted-bugs/ reads") {
        let path = entry.expect("an entry").path();
        if path.extension() != Some(OsStr::new("toml")) {
            continue;
        }
        let text = fs::read_to_string(&path).expect("a planted bug reads");
        let plant: Plant =
            toml::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_eq!(plant.format, 1, "{}", path.display());
        assert_eq!(path.file_stem(), Some(OsStr::new(&plant.id)), "its name");
        assert!(!plant.caught_by.is_empty(), "{}: caught by what?", plant.id);
        assert!(
            plant.file.is_relative() && plant.file.starts_with("crates"),
            "{}: a planted bug is in the kernel",
            plant.id
        );
        plants.push(plant);
    }
    plants.sort_by(|a, b| a.id.cmp(&b.id));
    plants
}

/// Each planted bug is caught by the scenarios it names.
///
/// A kernel change may move the line a bug is planted on, and cannot change
/// the judge in the same pull request. So a bug that can no longer be planted
/// is reported, and fails only when it leaves a family that runs with none.
#[test]
fn every_planted_bug_is_caught() {
    let all = scenarios();
    let states = states(&all);
    let scratch = scratch();
    let good = scratch.path().join("kernel");
    build(&repository(), None, &good)
        .unwrap_or_else(|why| panic!("the kernel does not build:\n{why}"));
    // Always the same place, so that cargo builds again only what differs.
    let planted = Path::new(env!("CARGO_TARGET_TMPDIR")).join("planted");
    let (copy, target) = (planted.join("sources"), planted.join("target"));
    mirror(&repository(), &copy).expect("the sources copy");

    let mut covered = BTreeSet::new();
    let mut wanted = BTreeSet::new();
    let mut bugs = Vec::new();
    for plant in plants() {
        for id in &plant.caught_by {
            assert!(all.iter().any(|s| s.id == *id), "there is no scenario {id}");
            assert!(
                states.runs(id) && !states.lists(id),
                "{}: '{id}' does not pass on the kernel, so it catches nothing",
                plant.id
            );
        }
        let path = copy.join(&plant.file);
        let source = fs::read_to_string(&path).unwrap_or_default();
        let places = source.matches(&plant.find).count();
        if places != 1 {
            say(&format!(
                "stale: {} is found {places} times in {}: {}",
                plant.id,
                plant.file.display(),
                plant.title
            ));
            continue;
        }
        fs::write(&path, source.replacen(&plant.find, &plant.replace, 1)).expect("planted");
        let binary = scratch.path().join(format!("kernel-{}", plant.id));
        let built = build(&copy, Some(&target), &binary);
        fs::write(&path, &source).expect("taken out again");
        if let Err(why) = built {
            say(&format!("stale: {} no longer builds:\n{why}", plant.id));
            continue;
        }
        covered.extend(plant.caught_by.iter().map(|id| family(id)));
        wanted.extend(plant.caught_by.iter().cloned());
        bugs.push(PlantedBug {
            id: plant.id.clone(),
            adapter: Box::new(adapter(&plant.id, &binary)),
            caught_by: plant.caught_by,
        });
    }
    let run: Vec<Scenario> = all
        .iter()
        .filter(|s| wanted.contains(&s.id))
        .cloned()
        .collect();
    let report = check_planted(&run, &mut adapter("the kernel", &good), bugs);
    say(&report.render());
    assert!(report.ok(), "\n{}", report.render());
    let families: BTreeSet<String> = all
        .iter()
        .filter(|s| states.runs(&s.id))
        .map(|s| family(&s.id))
        .collect();
    let bare: Vec<&String> = families.difference(&covered).collect();
    assert!(bare.is_empty(), "no planted bug is left for: {bare:?}");
}

fn family(id: &str) -> String {
    id.split('-').next().unwrap_or_default().to_owned()
}

/// Make `to` the same as `from`, without what is built or fetched. A file that
/// is the same already is left alone.
fn mirror(from: &Path, to: &Path) -> io::Result<()> {
    const LEFT_OUT: &[&str] = &["target", "node_modules", ".git"];
    fs::create_dir_all(to)?;
    let mut kept = BTreeSet::new();
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let kind = entry.file_type()?;
        if LEFT_OUT.iter().any(|n| name == *n) || !(kind.is_dir() || kind.is_file()) {
            continue;
        }
        let (path, to) = (entry.path(), to.join(&name));
        kept.insert(name);
        if kind.is_dir() {
            mirror(&path, &to)?;
            continue;
        }
        let source = fs::read(&path)?;
        if fs::read(&to).ok().as_ref() != Some(&source) {
            fs::write(&to, source)?;
        }
    }
    for entry in fs::read_dir(to)? {
        let entry = entry?;
        if !kept.contains(&entry.file_name()) {
            if entry.file_type()?.is_dir() {
                fs::remove_dir_all(entry.path())?;
            } else {
                fs::remove_file(entry.path())?;
            }
        }
    }
    Ok(())
}
