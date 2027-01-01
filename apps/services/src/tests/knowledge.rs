//! The owner's published knowledge, from publications made here. Everything in
//! them is invented: a lighthouse nobody keeps.

use serde_json::json;

use super::*;
use crate::knowledge::{Ask, Library, READ, Source, Unverified};
use crate::{Diagnostic, sha256_hex};

/// The name of the directory that holds a publication's files.
const TREE: &str = "library";

const LAMP: &str = "# The lamp\n\nLight it at dusk.\nTrim the wick on Mondays.\n";
const BOAT: &str = "# The boat\n\nIt leaks. Bail before you row.\n";

/// How long an agent's read may take. None here comes near it.
pub(super) const PATIENCE: Duration = Duration::from_secs(60);

/// The documents of the first publication.
pub(super) const DOCUMENTS: &[(&str, &str)] = &[
    ("guides/lamp.md", LAMP),
    ("guides/boat.md", BOAT),
    ("notes.md", "No title here.\n"),
    // What is published beside the documents, and is none.
    (".store/hidden.md", "# Hidden\n"),
    ("index.json", "{}"),
];

/// A source revision made of one digit.
pub(super) fn revision(digit: char) -> String {
    digit.to_string().repeat(40)
}

/// A publisher, and the directory it publishes in.
pub(super) struct Publisher(tempfile::TempDir);

impl Publisher {
    pub(super) fn new() -> Self {
        Publisher(tempfile::tempdir().expect("tempdir"))
    }

    pub(super) fn source(&self) -> Source {
        Source {
            publications: self.0.path().to_owned(),
            tree: TREE.into(),
        }
    }

    fn version(&self, digit: char) -> PathBuf {
        self.0.path().join(format!("version-{digit}"))
    }

    fn tree(&self, digit: char) -> PathBuf {
        self.version(digit).join(TREE)
    }

    /// Writes a version, and links to it.
    pub(super) fn publish(&self, digit: char, documents: &[(&str, &str)]) {
        for (path, text) in documents {
            let at = self.tree(digit).join(path);
            std::fs::create_dir_all(at.parent().expect("a parent")).expect("made");
            std::fs::write(at, text).expect("written");
        }
        let files: serde_json::Map<String, serde_json::Value> = documents
            .iter()
            .map(|(path, text)| {
                let listed = json!({"sha256": sha256_hex(text.as_bytes()), "mode": "0644"});
                ((*path).to_owned(), listed)
            })
            .collect();
        self.record(
            digit,
            &json!({"startingCommit": revision(digit), "files": files}),
        );
        self.link(&self.version(digit));
    }

    /// Writes a version's two records, which agree with each other.
    fn record(&self, digit: char, baseline: &serde_json::Value) {
        let baseline = baseline.to_string();
        let receipt = json!({
            "sourceCommit": revision(digit),
            "baselineSha256": sha256_hex(baseline.as_bytes()),
        });
        let version = self.version(digit);
        std::fs::write(version.join("baseline.json"), baseline).expect("written");
        std::fs::write(version.join("publication.json"), receipt.to_string()).expect("written");
    }

    /// Moves the link, in one step.
    fn link(&self, to: &Path) {
        let next = self.0.path().join("next");
        std::os::unix::fs::symlink(to, &next).expect("linked");
        std::fs::rename(next, self.0.path().join("current")).expect("moved");
    }
}

/// A library with no publications.
pub(super) fn no_knowledge() -> Arc<Library> {
    Arc::new(Library::new(None, Arc::new(|_| {}), PATIENCE))
}

/// The library of `publisher`, and what it reports.
fn library(publisher: &Publisher) -> (Library, Arc<Mutex<Vec<Diagnostic>>>) {
    let reported = Arc::new(Mutex::new(Vec::new()));
    let to = Arc::clone(&reported);
    let diag = Arc::new(move |d| to.lock().expect("unpoisoned").push(d));
    let library = Library::new(Some(publisher.source()), diag, PATIENCE);
    (library, reported)
}

fn everything() -> Ask {
    Ask {
        path: None,
        find: None,
        from: 0,
        revision: None,
    }
}

fn path(path: &str) -> Ask {
    Ask {
        path: Some(path.into()),
        ..everything()
    }
}

fn find(text: &str) -> Ask {
    Ask {
        find: Some(text.into()),
        ..everything()
    }
}

/// What the agent gets, as the tool cuts it.
fn told(library: &Library, ask: &Ask) -> String {
    READ.result(library.answer(ask).expect("an answer"))
}

fn head(digit: char) -> String {
    format!(
        "Revision {} of the owner's published knowledge.\n",
        revision(digit)
    )
}

/// Every answer names the revision it is from. Only documents are listed,
/// found and read.
#[test]
fn documents_are_listed_found_and_read_from_a_named_revision() {
    let publisher = Publisher::new();
    publisher.publish('a', DOCUMENTS);
    let (library, _) = library(&publisher);
    let told = |ask| told(&library, &ask);
    let head = head('a');

    assert_eq!(
        told(everything()),
        format!(
            "{head}Documents (3):\nguides/boat.md: The boat\nguides/lamp.md: The lamp\nnotes.md"
        )
    );
    assert_eq!(
        told(find("WICK")),
        format!("{head}Documents that contain it (1):\nguides/lamp.md: Trim the wick on Mondays.")
    );
    assert_eq!(
        told(find("guides/b")),
        format!("{head}Documents that contain it (1):\nguides/boat.md")
    );
    assert!(told(find("hidden")).contains("No document contains that text"));
    assert_eq!(told(path("guides/lamp.md")), format!("{head}{LAMP}"));

    for missing in [
        "guides",
        "guides/oar.md",
        ".store/hidden.md",
        "index.json",
        "../publication.json",
    ] {
        let why = library.answer(&path(missing)).expect_err("none");
        assert!(why.contains(&revision('a')), "{why}");
        assert!(why.contains("no document of that path"), "{why}");
    }
}

/// The next read is from the new publication, and nobody has to restart
/// anything. Parts of two revisions are never put together.
#[test]
fn a_new_publication_is_read_at_once_and_never_mixed_with_the_old_one() {
    let publisher = Publisher::new();
    let long = |word: &str| format!("# Log\n{}", word.repeat(4_000));
    let (old, new) = (long("calm\u{20ac} "), long("storm "));
    publisher.publish('a', &[("log.md", &old)]);
    let (library, _) = library(&publisher);

    let (mut read, mut ask) = (String::new(), path("log.md"));
    loop {
        let part = told(&library, &ask);
        assert!(part.len() <= READ.result_limit);
        let part = part.strip_prefix(&head('a')).expect("names its revision");
        match part.split_once("\n[Cut here.") {
            Some((shown, line)) => {
                read += shown;
                assert!(line.contains(&format!("from={} ", read.len())), "{line}");
                ask.from = read.len();
                ask.revision = Some(revision('a'));
            }
            None => {
                read += part;
                break;
            }
        }
    }
    assert_eq!(read, old);

    publisher.publish('b', &[("log.md", &new)]);
    let why = library.answer(&ask).expect_err("the revision is another");
    assert!(why.contains(&format!("now revision {}", revision('b'))));
    let again = told(&library, &path("log.md"));
    assert!(again.starts_with(&format!("{}# Log\nstorm ", head('b'))));
}

#[test]
fn arguments_that_contradict_each_other_are_refused() {
    let asked = |args| (READ.action)(&args);
    for (args, why) in [
        (json!({"path": "a.md", "find": "b"}), "not both"),
        (json!({"find": " "}), "find is empty"),
        (json!({"path": "a.md", "from": 5}), "from needs revision"),
        (json!({"section": "x"}), "unknown field `section`"),
    ] {
        let said = asked(args).expect_err("refused");
        assert!(said.contains(why), "{said}");
    }
    let whole = json!({"path": "a.md", "from": 5, "revision": revision('a')});
    asked(whole).expect("taken");
    asked(json!({})).expect("taken");
}

fn open_to(mode: u32, path: &Path) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("mode");
}

/// Each way a publication can be other than what was published, on one that
/// was fine. None is served, and no earlier one in its place.
#[test]
fn a_publication_that_is_not_what_was_published_is_not_served() {
    type Harm = fn(&Publisher);
    let harms: &[(&str, Harm)] = &[
        ("is not the file published", |p| {
            std::fs::write(p.tree('b').join("notes.md"), "Edited.\n").expect("written");
        }),
        ("\"more.md\" for one", |p| {
            std::fs::write(p.tree('b').join("more.md"), "Added.\n").expect("written");
        }),
        ("\"notes.md\" for one", |p| {
            std::fs::remove_file(p.tree('b').join("notes.md")).expect("removed");
        }),
        ("neither a file nor a directory", |p| {
            let notes = p.tree('b').join("notes.md");
            std::fs::remove_file(&notes).expect("removed");
            std::os::unix::fs::symlink(p.tree('a').join("notes.md"), notes).expect("linked");
        }),
        ("not a directory", |p| {
            std::fs::remove_dir_all(p.tree('b')).expect("removed");
            std::os::unix::fs::symlink(p.tree('a'), p.tree('b')).expect("linked");
        }),
        ("baseline.json is not the one published", |p| {
            let empty = json!({"startingCommit": revision('b'), "files": {}});
            let at = p.version('b').join("baseline.json");
            std::fs::write(at, empty.to_string()).expect("written");
        }),
        ("two source revisions", |p| {
            p.record('b', &json!({"startingCommit": revision('c'), "files": {}}));
        }),
        ("\"../publication.json\" for one", |p| {
            let outside = json!({"../publication.json": {"sha256": ""}});
            let baseline = json!({"startingCommit": revision('b'), "files": outside});
            std::fs::remove_dir_all(p.tree('b')).expect("removed");
            std::fs::create_dir(p.tree('b')).expect("made");
            p.record('b', &baseline);
        }),
        ("not a link to a version beside it", |p| {
            let current = p.0.path().join("current");
            std::fs::remove_file(&current).expect("removed");
            std::fs::rename(p.version('b'), current).expect("moved");
        }),
        ("not a link to a version beside it", |p| {
            p.link(&p.tree('b'));
        }),
        ("can be written by others", |p| open_to(0o777, p.0.path())),
        ("can be written by others", |p| {
            open_to(0o775, &p.version('b'));
        }),
        ("can be written by others", |p| open_to(0o775, &p.tree('b'))),
        ("can be written by others", |p| {
            open_to(0o757, &p.tree('b').join("guides"));
        }),
        ("can be written by others", |p| {
            open_to(0o664, &p.version('b').join("publication.json"));
        }),
        ("can be written by others", |p| {
            open_to(0o646, &p.version('b').join("baseline.json"));
        }),
        ("can be written by others", |p| {
            open_to(0o664, &p.tree('b').join("notes.md"));
        }),
    ];
    for (why, harm) in harms {
        let publisher = Publisher::new();
        publisher.publish('a', DOCUMENTS);
        let (library, reported) = library(&publisher);
        library.latest().expect("verified");
        publisher.publish('b', DOCUMENTS);
        harm(&publisher);

        let found = library.latest().expect_err(why);
        assert!(matches!(found, Unverified::Broken(_)), "{why}: {found}");
        assert!(found.to_string().contains(why), "{why}: {found}");
        // The agent hears that there is none, and nothing of where it is.
        let said = library.answer(&everything()).expect_err(why);
        assert!(said.contains("(publication_broken)"), "{said}");
        assert!(!said.contains("version-b"), "{said}");
        // The operator hears of it once.
        let codes: Vec<_> = reported.lock().expect("unpoisoned").drain(..).collect();
        assert_eq!(codes.len(), 1, "{codes:?}");
        assert_eq!(codes[0].code, "publication_broken");
    }
}

/// An agent does not wait for a check that takes long. It is told to ask
/// again, and the operator hears of it.
#[tokio::test]
async fn a_read_that_takes_too_long_is_refused() {
    let publisher = Publisher::new();
    publisher.publish('a', DOCUMENTS);
    let (to, reported) = std::sync::mpsc::channel();
    let to = Mutex::new(to);
    let diag = Arc::new(move |d: Diagnostic| {
        to.lock().expect("unpoisoned").send(d.code).expect("kept");
    });
    let library = Library::new(Some(publisher.source()), diag, Duration::from_millis(1));
    let library = Arc::new(library);

    let checking = Arc::clone(&library.reading).lock_owned().await;
    let why = library.answer_in_time(everything()).await;
    let why = why.expect_err("another read is being made");
    assert!(why.contains("(knowledge_not_ready)"), "{why}");
    assert!(why.contains("Call knowledge_read again"), "{why}");
    assert_eq!(
        reported.try_iter().collect::<Vec<_>>(),
        ["knowledge_not_ready"]
    );
    drop(checking);
    library.latest().expect("and it can be read later");
}

/// None configured, none published yet, and then one.
#[test]
fn with_no_publication_the_answer_says_so_until_there_is_one() {
    let why = no_knowledge().answer(&everything()).expect_err("none");
    assert!(why.contains("(knowledge_not_configured)"), "{why}");

    let publisher = Publisher::new();
    let (library, reported) = library(&publisher);
    for _ in 0..2 {
        let why = library.answer(&everything()).expect_err("none");
        assert!(why.contains("(publication_unreadable)"), "{why}");
    }
    assert_eq!(reported.lock().expect("unpoisoned").len(), 1);

    publisher.publish('a', DOCUMENTS);
    assert!(told(&library, &everything()).starts_with(&head('a')));
}

#[test]
fn knowledge_is_configured_by_an_absolute_path_and_one_directorys_name() {
    let dir = tempfile::tempdir().expect("tempdir");
    let load = |knowledge: serde_json::Value| {
        let text = config_json(Path::new("/tmp/feed.sock"), &[]);
        let mut file: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        file["knowledge"] = knowledge;
        load_config(dir.path(), &file.to_string())
    };
    let cfg = load(json!({"publications": "/srv/published", "tree": TREE})).expect("loads");
    let source = cfg.knowledge.expect("configured");
    assert_eq!(source.publications, Path::new("/srv/published"));
    assert_eq!(source.tree, TREE);

    let err = load(json!({"publications": "published", "tree": TREE})).expect_err("relative");
    assert!(err.contains("absolute"), "{err}");
    for tree in ["", ".", "..", "a/b"] {
        let err = load(json!({"publications": "/srv", "tree": tree})).expect_err("no name");
        assert!(err.contains("the name of one directory"), "{err}");
    }
}
