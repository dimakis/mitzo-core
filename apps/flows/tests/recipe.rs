//! Recipe assembly against docs/flows.md section 4.3: slice 5's acceptance
//! tests, against a fake pull-request watch.

mod common;

use std::collections::BTreeMap;

use mitzo_flows::Definition;
use mitzo_flows::lists::SourceKind;
use mitzo_flows::recipe::*;

/// A full commit ID made of one repeated hex digit.
fn h(c: char) -> String {
    c.to_string().repeat(40)
}

fn v1() -> Definition {
    common::valid("version-1.toml")
}

/// Version 1 with the planner taking images (its route's model does).
fn v1_planner_sees_images() -> Definition {
    let text = common::version_1_text();
    let edited = text.replacen(
        "profile = { id = \"planner\", revision = 2 }",
        "profile = { id = \"planner\", revision = 2 }\nimages = true",
        1,
    );
    assert_ne!(edited, text);
    mitzo_flows::validate(&edited, &common::capabilities()).unwrap()
}

fn with_cap(mut d: Definition, recipe: &str, max_bytes: u64) -> Definition {
    d.recipes.get_mut(recipe).unwrap().max_bytes = max_bytes;
    d
}

/// A pull-request watch that serves what it holds, at the heads it holds.
#[derive(Default)]
struct FakeWatch {
    diffs: BTreeMap<String, String>,
    files: BTreeMap<(String, String), FileAt>,
}

impl FakeWatch {
    fn diff(mut self, head: &str, d: &str) -> Self {
        self.diffs.insert(head.into(), d.into());
        self
    }
    fn text(mut self, head: &str, path: &str, t: &str) -> Self {
        self.files
            .insert((head.into(), path.into()), FileAt::Text(t.into()));
        self
    }
    fn image(mut self, head: &str, path: &str, n: usize) -> Self {
        self.files.insert(
            (head.into(), path.into()),
            FileAt::Image {
                media_type: "image/png".into(),
                bytes: vec![0x89; n],
            },
        );
        self
    }
}

impl PullRequestWatch for FakeWatch {
    fn diff(&self, head: &str) -> Result<String, Unavailable> {
        self.diffs
            .get(head)
            .cloned()
            .ok_or_else(|| Unavailable::new(format!("no diff at {head}")))
    }
    fn file(&self, head: &str, path: &str) -> Result<FileAt, Unavailable> {
        self.files
            .get(&(head.into(), path.into()))
            .cloned()
            .ok_or_else(|| Unavailable::new(format!("no {path} at {head}")))
    }
}

const DIFF: &str = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -10,2 +10,3 @@ fn f()\n-old\n+new\n+newer\n";

fn lib_rs() -> String {
    (1..=100).map(|n| format!("line {n}\n")).collect()
}

/// A watch serving `DIFF` and `src/lib.rs` at head `a`.
fn watch_a() -> FakeWatch {
    FakeWatch::default()
        .diff(&h('a'), DIFF)
        .text(&h('a'), "src/lib.rs", &lib_rs())
}

fn run() -> RunSources {
    RunSources {
        brief: Supply::Have(vec![Part::Text("Fix the parser.\n".into())]),
        plan: Supply::Have("1. Change parse.rs.\n".into()),
        ..RunSources::default()
    }
}

fn text_of(c: &Context) -> String {
    c.parts
        .iter()
        .filter_map(|p| match p {
            Part::Text(t) => Some(t.as_str()),
            Part::Image { .. } => None,
        })
        .collect()
}

fn source(c: &Context, kind: SourceKind) -> &SourceRecord {
    c.sources.iter().find(|s| s.kind == kind).unwrap()
}

fn assert_within_cap(c: &Context) {
    let sum: u64 = c.parts.iter().map(Part::len).sum();
    assert_eq!(sum, c.bytes);
    assert!(c.bytes <= c.max_bytes, "{} > {}", c.bytes, c.max_bytes);
}

#[test]
fn a_missing_required_diff_fails_the_step_with_context_unavailable_before_any_delivery() {
    let d = v1();
    // The watch has no diff at this head.
    let watch = FakeWatch::default().text(&h('a'), "src/lib.rs", &lib_rs());
    let e = assemble(&d, "review", Some(&h('a')), &run(), &watch).unwrap_err();
    assert_eq!(e.code(), "context_unavailable");
    assert!(matches!(
        e,
        RecipeError::ContextUnavailable {
            source: SourceKind::Diff,
            index: 2,
            ..
        }
    ));
    // No head yet: the diff cannot be had either.
    let e = assemble(&d, "review", None, &run(), &watch_a()).unwrap_err();
    assert_eq!(e.code(), "context_unavailable");
    // A failure returns no context, so nothing can be handed over.
}

#[test]
fn a_report_naming_another_head_fails_with_head_mismatch() {
    let d = v1();
    let c = assemble(&d, "review", Some(&h('a')), &run(), &watch_a()).unwrap();
    assert_eq!(c.head.as_deref(), Some(h('a').as_str()));
    assert!(text_of(&c).contains(&h('a')), "the context names its head");
    assert_eq!(c.check_report_head(Some(&h('a'))), Ok(()));
    let e = c.check_report_head(Some(&h('b'))).unwrap_err();
    assert_eq!(e.code(), "head_mismatch");
    assert_eq!(
        c.check_report_head(None).unwrap_err().code(),
        "head_mismatch"
    );
    // A recipe without head_must_match takes a report naming any head.
    let c = assemble(&d, "implement", Some(&h('a')), &run(), &watch_a()).unwrap();
    assert_eq!(c.check_report_head(Some(&h('b'))), Ok(()));
}

#[test]
fn the_cap_is_never_exceeded() {
    // Every cap from tiny to roomy, against sources of growing size: either
    // a context within the cap, or a required source refused over the cap.
    let mut seed: u64 = 7;
    let mut next = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        seed >> 33
    };
    let mut delivered = 0;
    let mut refused = 0;
    for round in 0..400 {
        let cap = 1 + next() % 1000;
        let plan = "p".repeat((next() % 3000) as usize);
        let brief = "é".repeat((next() % 800) as usize);
        let findings = "f".repeat((next() % 2000) as usize);
        let mut sources = run();
        sources.plan = Supply::Have(plan);
        sources.brief = Supply::Have(vec![Part::Text(brief)]);
        sources
            .findings
            .insert("review".into(), Supply::Have(findings));
        let d = with_cap(v1(), "review", cap);
        match assemble(&d, "review", Some(&h('a')), &sources, &watch_a()) {
            Ok(c) => {
                assert_within_cap(&c);
                assert_eq!(c.max_bytes, cap, "round {round}");
                delivered += 1;
            }
            Err(e) => {
                assert_eq!(e.code(), "context_over_cap", "round {round}: {e}");
                refused += 1;
            }
        }
    }
    assert!(delivered > 20 && refused > 20, "{delivered} / {refused}");
}

#[test]
fn an_optional_source_is_cut_and_the_cut_stated() {
    let mut sources = run();
    sources.plan = Supply::Have("x".repeat(5000));
    // Room for everything but the whole plan.
    let d = with_cap(v1(), "review", 2000);
    let c = assemble(&d, "review", Some(&h('a')), &sources, &watch_a()).unwrap();
    assert_within_cap(&c);
    let plan = source(&c, SourceKind::Plan);
    let SourceState::Cut { full_bytes } = plan.state else {
        panic!("plan not cut: {:?}", plan.state)
    };
    assert!(full_bytes > 5000);
    assert!(plan.bytes < full_bytes);
    let text = text_of(&c);
    let at = text
        .find("[plan cut to stay under the cap: ")
        .expect("the cut is stated");
    assert!(text[at..].contains(&format!(" of {full_bytes} bytes delivered]")));
    // The required diff still came whole, after the cut plan.
    assert_eq!(source(&c, SourceKind::Diff).state, SourceState::Delivered);
    assert!(text.contains("+newer"));
}

#[test]
fn an_optional_source_with_no_room_even_to_say_so_is_recorded_left_out() {
    let mut sources = run();
    sources.brief_paths = vec!["docs/a.md".into()];
    let watch = FakeWatch::default().text(&h('a'), "docs/a.md", &"y".repeat(500));
    let roomy = assemble(&v1(), "design", Some(&h('a')), &sources, &watch).unwrap();
    // A cap that holds the opening line and the brief, and nothing more.
    let cap = roomy.parts[0].len() + source(&roomy, SourceKind::Brief).bytes;
    let d = with_cap(v1(), "plan", cap);
    let c = assemble(&d, "design", Some(&h('a')), &sources, &watch).unwrap();
    assert_within_cap(&c);
    let files = source(&c, SourceKind::Files);
    assert!(matches!(
        files.state,
        SourceState::LeftOut { stated: false, .. }
    ));
    assert_eq!(files.bytes, 0);
}

#[test]
fn a_required_source_that_does_not_fit_fails_with_context_over_cap() {
    let d = with_cap(v1(), "review", 120);
    let e = assemble(&d, "review", Some(&h('a')), &run(), &watch_a()).unwrap_err();
    assert_eq!(e.code(), "context_over_cap");
    assert!(matches!(
        e,
        RecipeError::ContextOverCap {
            source: SourceKind::Diff,
            ..
        }
    ));
}

#[test]
fn an_image_never_reaches_a_text_only_role() {
    let mut sources = run();
    sources.brief = Supply::Have(vec![
        Part::Text("See the screenshot.\n".into()),
        Part::Image {
            name: "screenshot.png".into(),
            media_type: "image/png".into(),
            bytes: vec![1; 64],
        },
    ]);
    sources.brief_paths = vec!["docs/diagram.png".into(), "docs/notes.md".into()];
    let watch = FakeWatch::default()
        .image(&h('a'), "docs/diagram.png", 128)
        .text(&h('a'), "docs/notes.md", "notes");

    // Version 1's planner does not set images: text only.
    let c = assemble(&v1(), "design", Some(&h('a')), &sources, &watch).unwrap();
    assert!(c.parts.iter().all(|p| matches!(p, Part::Text(_))));
    assert_eq!(source(&c, SourceKind::Brief).images_stripped, 1);
    assert_eq!(source(&c, SourceKind::Files).images_stripped, 1);
    let text = text_of(&c);
    assert!(text.contains("[image `screenshot.png` left out: this role takes text only]"));
    assert!(text.contains("[image `docs/diagram.png` left out: this role takes text only]"));
    assert!(text.contains("notes"));

    // The same with a planner that takes images: both reach it.
    let c = assemble(
        &v1_planner_sees_images(),
        "design",
        Some(&h('a')),
        &sources,
        &watch,
    )
    .unwrap();
    let images: Vec<&str> = c
        .parts
        .iter()
        .filter_map(|p| match p {
            Part::Image { name, .. } => Some(name.as_str()),
            Part::Text(_) => None,
        })
        .collect();
    assert_eq!(images, ["screenshot.png", "docs/diagram.png"]);
    assert_within_cap(&c);
}

#[test]
fn an_empty_source_is_delivered_empty_and_says_so() {
    // No earlier findings and no gate report yet: not unavailable.
    let c = assemble(&v1(), "implement", Some(&h('a')), &run(), &watch_a()).unwrap();
    assert_eq!(source(&c, SourceKind::Findings).state, SourceState::Empty);
    assert_eq!(source(&c, SourceKind::GateReport).state, SourceState::Empty);
    let text = text_of(&c);
    assert!(text.contains("## gate_report\n(none yet)\n"));
}

#[test]
fn an_optional_source_that_cannot_be_had_is_left_out_and_said() {
    let mut sources = run();
    sources.plan = Supply::Unavailable("the planner's report was refused".into());
    let c = assemble(&v1(), "review", Some(&h('a')), &sources, &watch_a()).unwrap();
    assert_eq!(
        source(&c, SourceKind::Plan).state,
        SourceState::LeftOut {
            reason: "the planner's report was refused".into(),
            stated: true
        }
    );
    assert!(text_of(&c).contains("[plan left out: the planner's report was refused]"));
}

#[test]
fn every_code_source_is_read_at_the_step_s_head() {
    // The watch holds a different file at another head; only head a's is read.
    let watch = watch_a()
        .diff(&h('b'), "+++ b/src/lib.rs\n@@ -1 +1 @@\n+other\n")
        .text(&h('b'), "src/lib.rs", "other head\n");
    let c = assemble(&v1(), "review", Some(&h('a')), &run(), &watch).unwrap();
    let text = text_of(&c);
    assert!(text.contains("+newer"));
    assert!(!text.contains("other head"));
    // Excerpts: 40 lines either side of new lines 10-12, clamped to the file.
    assert!(text.contains("### src/lib.rs (lines 1-52)\n1: line 1\n"));
    assert!(text.contains("52: line 52\n"));
    assert!(!text.contains("53: line 53"));
}

/// The review's excerpts with `diff` and `src/lib.rs` at head a, and
/// nothing else: a path the diff never changed cannot be read.
fn excerpts_for(diff: &str) -> (SourceState, String) {
    let watch = FakeWatch::default()
        .diff(&h('a'), diff)
        .text(&h('a'), "src/lib.rs", &lib_rs());
    let c = assemble(&v1(), "review", Some(&h('a')), &run(), &watch).unwrap();
    (source(&c, SourceKind::Excerpts).state.clone(), text_of(&c))
}

#[test]
fn an_added_line_that_looks_like_a_header_stays_a_line_of_its_hunk() {
    // Added lines `++ b/other.rs` and `++ x` show as `+++ ...` inside the
    // first hunk; the second hunk (new line 95) still belongs to src/lib.rs,
    // and other.rs, which the diff never changed, is never read.
    let diff = "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n\
                @@ -10,2 +10,4 @@ fn f()\n line 10\n+++ b/other.rs\n+++ x\n line 11\n\
                @@ -93 +95 @@\n-old\n+line 95\n";
    let (state, text) = excerpts_for(diff);
    assert_eq!(state, SourceState::Delivered);
    // Lines up to 100 are only reached through the second hunk (95 + 40,
    // clamped); the first alone stops at 53.
    assert!(text.contains("100: line 100\n"), "{text}");
    assert!(!text.contains("other.rs ("));
}

#[test]
fn a_quoted_header_path_is_read() {
    let diff = "diff --git \"a/src/lib.rs\" \"b/src/lib.rs\"\n--- \"a/src/lib.rs\"\n\
                +++ \"b/src/l\\151b.rs\"\n@@ -10,2 +10,3 @@\n-old\n+new\n+newer\n";
    let (state, text) = excerpts_for(diff);
    assert_eq!(state, SourceState::Delivered);
    assert!(text.contains("### src/lib.rs (lines 1-52)\n"), "{text}");
}

#[test]
fn a_hunk_without_counts_counts_one_line() {
    // `@@ -5 +5 @@`: one line each side; the next header starts a new file.
    let diff = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -5 +5 @@\n-old\n+line 5\n\
                --- a/gone.rs\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n";
    let (state, text) = excerpts_for(diff);
    assert_eq!(state, SourceState::Delivered);
    assert!(text.contains("### src/lib.rs (lines 1-45)\n"), "{text}");
    assert!(!text.contains("### gone.rs"));
}

#[test]
fn a_diff_it_cannot_read_leaves_the_excerpts_out_and_says_why() {
    // A header path without `b/`: not silently skipped.
    let diff = "--- src/lib.rs\n+++ src/lib.rs\n@@ -10 +10 @@\n-old\n+new\n";
    let (state, text) = excerpts_for(diff);
    match state {
        SourceState::LeftOut { reason, stated } => {
            assert!(stated);
            assert!(reason.contains("the diff could not be read"), "{reason}");
            assert!(reason.contains("without the `b/` prefix"), "{reason}");
        }
        other => panic!("expected the excerpts left out, got {other:?}"),
    }
    assert!(text.contains("[excerpts left out: the diff could not be read"));
}

#[test]
fn the_digest_and_byte_counts_are_recorded_and_stable() {
    let d = v1();
    let a = assemble(&d, "review", Some(&h('a')), &run(), &watch_a()).unwrap();
    let b = assemble(&d, "review", Some(&h('a')), &run(), &watch_a()).unwrap();
    assert_eq!(a, b);
    assert!(a.digest.starts_with("sha256:") && a.digest.len() == 71);
    assert_eq!(a.digest, context_digest(&a.parts));
    // One changed byte changes the digest.
    let mut other = run();
    other.plan = Supply::Have("1. Change parse.rs!\n".into());
    let c = assemble(&d, "review", Some(&h('a')), &other, &watch_a()).unwrap();
    assert_ne!(a.digest, c.digest);
    // source_bytes is the step_intent record's: kinds as the schema names
    // them, and with the opening line, the whole context.
    let counts = a.source_bytes();
    let kinds: Vec<&str> = counts.keys().copied().collect();
    assert_eq!(kinds, ["brief", "diff", "excerpts", "findings", "plan"]);
    assert_eq!(counts.values().sum::<u64>() + a.parts[0].len(), a.bytes);
}

#[test]
fn only_a_role_turn_with_a_recipe_has_a_context() {
    let d = v1();
    let w = watch_a();
    assert_eq!(
        assemble(&d, "merge_gate", Some(&h('a')), &run(), &w)
            .unwrap_err()
            .code(),
        "no_recipe"
    );
    assert_eq!(
        assemble(&d, "nope", Some(&h('a')), &run(), &w)
            .unwrap_err()
            .code(),
        "unknown_step"
    );
}
