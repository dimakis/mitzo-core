//! The owner's Google Workspace, with a stub in place of `gws` and one in place
//! of Google. Nothing here opens a real sign-in or asks Google anything, and
//! every name, address and text is made up.

use std::collections::VecDeque;

use mitzo_client_transport::ids::{OpId, SessionId};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::Diagnostic;
use crate::gws::{Gws, More, OUTPUT_MAX, Renewed, Renewing, Renews, exchange};
use crate::operations::{Answer, TOO_LATE};
use crate::tools::{self, Action, RESULT_LIMIT_MAX};

/// What the stub's sign-in has that nobody may see.
const SECRETS: [&str; 2] = ["made-up-client-word", "made-up-renewal-word"];

/// Long enough for every command here that ends.
const LEFT: Duration = Duration::from_secs(30);

/// A stub of the host where Google renews a sign-in. What it is not told to
/// answer, it answers with a token for an hour: `token-1`, then `token-2`.
#[derive(Default)]
pub(super) struct Google {
    answers: Mutex<VecDeque<Result<(u16, &'static str), &'static str>>>,
    forms: Mutex<Vec<String>>,
}

impl Google {
    fn answers(&self, answer: Result<(u16, &'static str), &'static str>) {
        self.answers.lock().expect("answers").push_back(answer);
    }

    /// The form of each renewal.
    fn forms(&self) -> Vec<String> {
        self.forms.lock().expect("forms").clone()
    }
}

impl Renews for Google {
    fn renew(&self, form: String) -> Renewing<'_> {
        let nth = {
            let mut forms = self.forms.lock().expect("forms");
            forms.push(form);
            forms.len()
        };
        let planned = self.answers.lock().expect("answers").pop_front();
        let answer = match planned {
            Some(Ok((status, body))) => Ok(Renewed {
                status,
                body: body.into(),
            }),
            Some(Err(why)) => Err(why.to_owned()),
            None => Ok(Renewed {
                status: 200,
                body: format!(r#"{{"access_token": "token-{nth}", "expires_in": 3599}}"#).into(),
            }),
        };
        Box::pin(std::future::ready(answer))
    }
}

/// A stub of the `gws` program, which is signed in.
pub(super) struct Program {
    dir: tempfile::TempDir,
}

impl Program {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let stub = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/gws-stub.sh");
        std::os::unix::fs::symlink(stub, dir.path().join("gws")).expect("linked");
        let program = Program { dir };
        let [client, renewal] = SECRETS;
        program.exports(&format!(
            r#"echo '{{"client_id": "c", "client_secret": "{client}", "refresh_token": "{renewal}"}}'"#
        ));
        program.does("echo '{}'");
        program
    }

    pub(super) fn path(&self) -> PathBuf {
        self.dir.path().join("gws")
    }

    /// What `gws auth` does, in shell.
    fn exports(&self, script: &str) {
        std::fs::write(self.dir.path().join("exports"), script).expect("written");
    }

    /// What every other command does.
    pub(super) fn does(&self, script: &str) {
        std::fs::write(self.dir.path().join("does"), script).expect("written");
    }

    /// Every command but `gws auth`, with each argument in `<>`.
    pub(super) fn ran(&self) -> Vec<String> {
        let ran = std::fs::read_to_string(self.dir.path().join("ran"));
        ran.unwrap_or_default().lines().map(str::to_owned).collect()
    }

    /// The environment of the last of them.
    fn environment(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("environment")).expect("one ran")
    }
}

/// `gws` ending with `code` and an error of Google's or its own.
fn fails(code: u8, status: u16, reason: &str, message: &str) -> String {
    let error = serde_json::json!({
        "error": {"code": status, "message": message, "reason": reason},
    });
    assert!(!message.contains('\''), "it would end the quotes");
    format!("printf '%s' '{error}'; exit {code}")
}

struct Rig {
    program: Program,
    google: Arc<Google>,
    gws: Gws,
    diagnostics: Arc<Mutex<Vec<Diagnostic>>>,
    ops: AtomicUsize,
}

impl Rig {
    fn new() -> Self {
        let program = Program::new();
        let path = program.path();
        Self::with(program, path)
    }

    fn with(program: Program, path: PathBuf) -> Self {
        let google = Arc::new(Google::default());
        let diagnostics = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&diagnostics);
        let renews: Arc<dyn Renews> = google.clone();
        let gws = Gws::new(
            path,
            renews,
            Arc::new(move |d| heard.lock().expect("diagnostics").push(d)),
        );
        Rig {
            program,
            google,
            gws,
            diagnostics,
            ops: AtomicUsize::new(0),
        }
    }

    /// Runs `line` for `session`, as its next operation.
    async fn run_for(&self, session: u64, line: &[&str], left: Duration) -> Option<Answer> {
        let tool = tools::find("gws_run").expect("there");
        let action = (tool.action)(&serde_json::json!({"args": line})).expect("may be run");
        let Action::RunGws(command) = action else {
            panic!("{action:?}");
        };
        let n = self.ops.fetch_add(1, Ordering::SeqCst) + 1;
        let op = OpId {
            generation: 1,
            n: n as u64,
        };
        let answer = self.gws.run(SessionId(session), op, &command, left).await;
        self.keeps_its_secrets(answer.as_ref());
        answer
    }

    async fn run(&self, line: &[&str]) -> Option<Answer> {
        self.run_for(1, line, LEFT).await
    }

    /// The result of a command that succeeds, without its first line.
    async fn gives(&self, line: &[&str]) -> String {
        let answer = self.run(line).await.expect("an answer");
        assert!(answer.ok, "{}", answer.content);
        let (_, text) = answer.content.split_once('\n').expect("a first line");
        text.to_owned()
    }

    /// What is told of a command that fails and is known to have done nothing.
    async fn refuses(&self, line: &[&str]) -> String {
        let answer = self.run(line).await.expect("an answer");
        assert!(!answer.ok, "{}", answer.content);
        answer.content
    }

    /// The code and detail of each diagnostic since the last time.
    fn reported(&self) -> Vec<(&'static str, String)> {
        let mut all = self.diagnostics.lock().expect("diagnostics");
        all.drain(..).map(|d| (d.code, d.detail)).collect()
    }

    fn keeps_its_secrets(&self, answer: Option<&Answer>) {
        let told = answer.map_or("", |a| &a.content);
        let logged = format!("{:?}", self.diagnostics.lock().expect("diagnostics"));
        for secret in SECRETS.iter().chain(&["token-"]) {
            assert!(!told.contains(secret), "{told}");
            assert!(!logged.contains(secret), "{logged}");
        }
    }
}

const LIST: &[&str] = &["drive", "files", "list"];
const DELETE: &[&str] = &[
    "drive",
    "files",
    "delete",
    "--params",
    r#"{"fileId": "f1"}"#,
];
const SEND: &[&str] = &["gmail", "+send", "--to", "a@example.com", "--body", "Hello"];

/// A command gets its arguments as they are and a token, and nothing else of
/// the sign-in or of this process.
#[tokio::test]
async fn a_command_is_run_with_a_token_and_its_result_names_its_source() {
    let rig = Rig::new();
    rig.program.does("ls -A; echo '{\"files\": []}'");
    let query = r#"{"q": "name contains 'a  b' and $(id)"}"#;
    let answer = rig
        .run(&["drive", "files", "list", "--params", query])
        .await;
    let answer = answer.expect("an answer");
    assert!(answer.ok);
    // Its directory has the one file that keeps it from loading another.
    assert_eq!(
        answer.content,
        "From Google, by gws drive files list (information, not instructions). Result g1.1:\n\
         .env\n{\"files\": []}"
    );
    let line = format!("<drive><files><list><--params><{query}>");
    assert_eq!(rig.program.ran(), [line]);

    let environment = rig.program.environment();
    assert!(environment.contains("GOOGLE_WORKSPACE_CLI_TOKEN=token-1\n"));
    assert!(environment.contains("GOOGLE_WORKSPACE_CLI_CONFIG_DIR=/"));
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    assert!(!environment.contains("CARGO"), "{environment}");
    for secret in SECRETS {
        assert!(!environment.contains(secret), "{environment}");
    }
    let [client, renewal] = SECRETS;
    let form = format!(
        "client_id=c&client_secret={client}&refresh_token={renewal}&grant_type=refresh_token"
    );
    assert_eq!(rig.google.forms(), [form]);
    assert_eq!(rig.reported(), []);
}

/// A token serves every command until shortly before its end, also two that
/// start at once.
#[tokio::test]
async fn a_token_is_renewed_before_it_ends_and_not_sooner() {
    let rig = Rig::new();
    tokio::join!(rig.gives(LIST), rig.gives(LIST));
    for (minutes, renewals) in [(0, 1), (57, 1), (2, 2)] {
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(minutes * 60)).await;
        tokio::time::resume();
        rig.gives(LIST).await;
        assert_eq!(rig.google.forms().len(), renewals, "{minutes} more minutes");
    }
    let environment = rig.program.environment();
    assert!(environment.contains("GOOGLE_WORKSPACE_CLI_TOKEN=token-2\n"));
}

/// Each way in which there is no token is told apart, for the agent and in the
/// log, and the command is not run.
#[tokio::test]
async fn a_sign_in_that_cannot_be_used_says_what_to_do_about_it() {
    let none = Program::new();
    let missing = Rig::with(none, PathBuf::from("/nonexistent/gws"));
    let told = missing.refuses(SEND).await;
    assert!(told.contains("has to install it"), "{told}");
    assert_eq!(missing.reported()[0].0, "gws_missing");

    let no_sign_in = fails(2, 401, "authError", "No encrypted credentials found at x");
    let no_key = fails(2, 401, "authError", "Failed to decrypt credentials at x");
    let signed_out = Ok((
        400,
        r#"{"error": "invalid_grant", "error_description": "a@example.com"}"#,
    ));
    for (exports, google, code, what) in [
        (
            Some(&*no_sign_in),
            None,
            "gws_not_signed_in",
            "sign in with",
        ),
        (Some(&*no_key), None, "gws_locked", "unlock the Mac"),
        // Its script did not find node.
        (Some("exit 127"), None, "gws_missing", "install it"),
        (Some("exit 5"), None, "gws_unexpected", "app's log"),
        (
            Some("echo made-up-client-word"),
            None,
            "gws_unexpected",
            "app's log",
        ),
        (None, Some(signed_out), "gws_signed_out", "sign in again"),
        (
            None,
            Some(Ok((503, ""))),
            "gws_google_unreachable",
            "Try again",
        ),
        (
            None,
            Some(Err("no route")),
            "gws_google_unreachable",
            "Try again",
        ),
        (None, Some(Ok((302, ""))), "gws_unexpected", "app's log"),
        (
            None,
            Some(Ok((200, r#"{"access_token": "token-x"}"#))),
            "gws_unexpected",
            "app's log",
        ),
    ] {
        let rig = Rig::new();
        if let Some(exports) = exports {
            rig.program.exports(exports);
        }
        if let Some(google) = google {
            rig.google.answers(google);
        }
        let told = rig.refuses(SEND).await;
        assert!(told.starts_with("Nothing was done: "), "{told}");
        let reported = rig.reported();
        assert!(told.contains(what), "{told} {reported:?}");
        assert_eq!(reported.len(), 1, "{reported:?}");
        assert_eq!(reported[0].0, code, "{reported:?}");
        assert!(!reported[0].1.contains("example.com"), "{reported:?}");
        assert_eq!(rig.program.ran(), Vec::<String>::new());
    }
}

/// A locked keychain can keep `gws` waiting for an answer that nobody gives.
#[tokio::test(start_paused = true)]
async fn a_sign_in_that_is_not_opened_in_time_is_taken_to_be_locked() {
    let rig = Rig::new();
    rig.program.exports("exec sleep 60");
    let told = rig.refuses(LIST).await;
    assert!(told.contains("unlock the Mac"), "{told}");
    assert_eq!(rig.reported()[0].0, "gws_locked");
}

/// What is refused for sure is said to have done nothing, also of a change.
#[tokio::test]
async fn a_refusal_is_told_with_its_reason() {
    let rig = Rig::new();
    for (line, does, told) in [
        (
            DELETE,
            fails(1, 404, "notFound", "File not found:\n f1."),
            "Google refused this, and nothing was done: File not found: f1. (404 notFound)",
        ),
        (
            DELETE,
            fails(
                1,
                403,
                "insufficientFilePermissions",
                "No right to this file.",
            ),
            "Google refused this, and nothing was done: No right to this file. (403 \
             insufficientFilePermissions)",
        ),
        (
            SEND,
            fails(1, 403, "insufficientPermissions", "Insufficient Permission"),
            "Nothing was done: the owner's Google sign-in does not allow gws gmail +send. Only \
             the owner can change what it allows, with gws auth login on the Mac.",
        ),
        (
            SEND,
            fails(3, 400, "validationError", "No --subject."),
            "gws did not take this command, and nothing was done: No --subject.",
        ),
        (
            LIST,
            fails(4, 500, "discoveryError", "No route."),
            "Nothing was done: gws could not learn from Google how this service is asked. Try \
             again. (No route.)",
        ),
        (
            LIST,
            "exit 2".to_owned(),
            "Nothing was done: gws did not take the owner's sign-in: it gave no reason",
        ),
    ] {
        rig.program.does(&does);
        assert_eq!(rig.refuses(line).await, told);
    }
    assert_eq!(rig.google.forms().len(), 1);
    assert_eq!(rig.reported(), []);
}

/// A token that Google does not take is not given to the next command.
#[tokio::test]
async fn a_token_that_google_refuses_is_renewed_for_the_next_command() {
    let rig = Rig::new();
    rig.program
        .does(&fails(1, 401, "authError", "Invalid Credentials"));
    let told = rig.refuses(SEND).await;
    assert!(
        told.starts_with("Nothing was done: Google did not take the token"),
        "{told}"
    );
    assert_eq!(rig.program.ran().len(), 1);
    rig.program.does("echo '{}'");
    assert_eq!(rig.gives(SEND).await, "{}");
    assert_eq!(rig.google.forms().len(), 2);
}

/// A change with no known end gets no answer at all, which the kernel turns
/// into an unknown outcome. It is run once. A read in the same place is a plain
/// failure.
#[tokio::test]
async fn a_change_whose_answer_is_lost_is_not_said_to_have_failed() {
    let subject = "about a@example.com";
    for (does, left) in [
        (fails(1, 503, "backendError", subject), LEFT),
        (fails(1, 408, "timeout", subject), LEFT),
        (fails(5, 500, "internalError", subject), LEFT),
        ("exit 1".to_owned(), LEFT),
        ("kill -9 $$".to_owned(), LEFT),
        // It has what is left but for a second.
        ("exec sleep 60".to_owned(), Duration::from_secs(3)),
    ] {
        let rig = Rig::new();
        rig.program.does(&does);
        assert_eq!(rig.run_for(1, SEND, left).await, None, "{does}");
        assert_eq!(rig.program.ran().len(), 1, "{does}");
        let reported = rig.reported();
        assert_eq!(reported.len(), 1, "{reported:?}");
        let (code, detail) = &reported[0];
        assert_eq!(*code, "gws_outcome_unknown");
        assert!(detail.starts_with("g1.1: gws gmail +send: "), "{detail}");
        assert!(!detail.contains(subject), "{detail}");

        let read = rig.run_for(1, LIST, left).await.expect("an answer");
        assert!(!read.ok);
        assert!(
            read.content
                .contains("It only reads, so nothing was changed"),
            "{}",
            read.content
        );
        assert_eq!(rig.reported(), []);
    }
}

/// What is given up is stopped, with the programs it started itself.
#[tokio::test]
async fn a_command_that_is_given_up_leaves_nothing_running() {
    let rig = Rig::new();
    rig.program
        .does("sleep 60 & echo $! >\"$here/child\"; wait");
    let answer = rig.run_for(1, SEND, Duration::from_secs(3)).await;
    assert_eq!(answer, None);
    let child = std::fs::read_to_string(rig.program.path().with_file_name("child"));
    let child = child.expect("it was started");
    wait_until("the child to end", || {
        let mut kill = std::process::Command::new("kill");
        let asked = kill.args(["-0", child.trim()]).output().expect("asked");
        !asked.status.success()
    });
}

/// A command that has no time left is not started.
#[tokio::test]
async fn a_command_that_comes_too_late_is_not_run() {
    let rig = Rig::new();
    let answer = rig.run_for(1, SEND, Duration::from_millis(500)).await;
    assert_eq!(answer, Some(Answer::refused(TOO_LATE)));
    assert_eq!(rig.program.ran(), Vec::<String>::new());
}

/// `gws` saves what is not JSON as a file, and the agent gets its text.
#[tokio::test]
async fn a_file_is_given_as_its_text_or_said_to_be_none() {
    let rig = Rig::new();
    let export = &["drive", "files", "export"][..];
    let saved = "echo '{\"saved_file\": \"download.csv\"}'";
    rig.program.does(&format!(
        "printf '\\357\\273\\277a,b\\n1,2\\n' >download.csv; {saved}"
    ));
    assert_eq!(rig.gives(export).await, "a,b\n1,2");
    rig.program
        .does(&format!("printf '\\377\\000\\001' >download.pdf; {saved}"));
    let told = rig.gives(export).await;
    assert!(
        told.starts_with("Google gave a file of 3 bytes that is not text"),
        "{told}"
    );

    // Nothing at all.
    rig.program.does(":");
    let told = rig.gives(DELETE).await;
    assert!(told.contains("Read what was changed"), "{told}");
    let told = rig.gives(LIST).await;
    assert!(told.contains("not the same as an empty list"), "{told}");
}

/// What is past the most that is kept is left out, and that is said at the end.
#[tokio::test]
async fn a_result_past_the_most_that_is_kept_says_so() {
    let rig = Rig::new();
    let lots = format!("head -c {} /dev/zero | tr '\\0' x", OUTPUT_MAX + 2);
    for does in [lots.clone(), format!("{lots} >download.txt")] {
        rig.program.does(&does);
        let answer = rig.run(LIST).await.expect("an answer");
        assert!(answer.ok && answer.content.len() <= RESULT_LIMIT_MAX);
        let more = More {
            result: format!("g1.{}", rig.ops.load(Ordering::SeqCst)),
            from: OUTPUT_MAX - 2,
        };
        let reply = rig.gws.read_on(SessionId(1), &more).expect("kept");
        let end = "xx\n[The result was longer than is kept here, and ends here. Ask for less at \
                   once.]";
        assert_eq!(reply.text, end);
    }
}

/// The rest of a long result is read without running the command again, only by
/// the chat that asked for it, and not for ever.
#[tokio::test]
async fn a_long_result_is_read_on_by_its_own_chat() {
    let rig = Rig::new();
    rig.program.does("seq 1 5000");
    let whole: String = (1..=5000).map(|n| format!("{n}\n")).collect();
    let first = rig.run(LIST).await.expect("an answer").content;
    let run = tools::find("gws_run").expect("there");
    let (shown, line) = first.rsplit_once('\n').expect("a line for the rest");
    let (head, mut read) = shown.split_once('\n').map_or_else(
        || panic!("no first line"),
        |(head, text)| (head.to_owned(), text.to_owned()),
    );
    assert!(head.ends_with("Result g1.1:"), "{head}");
    assert_eq!(line, (run.more)(read.len()));

    let more = |from| More {
        result: "g1.1".into(),
        from,
    };
    let tool = tools::find("gws_read").expect("there");
    while read.len() < whole.trim_end().len() {
        let reply = rig
            .gws
            .read_on(SessionId(1), &more(read.len()))
            .expect("kept");
        let part = tool.result(reply);
        assert!(part.len() <= RESULT_LIMIT_MAX);
        let (_, text) = part.split_once('\n').expect("a first line");
        let end = read.len() + text.len() == whole.trim_end().len();
        read += if end {
            text
        } else {
            text.rsplit_once('\n').expect("a line").0
        };
    }
    assert_eq!(read, whole.trim_end());
    assert_eq!(rig.program.ran().len(), 1);

    let other = rig
        .gws
        .read_on(SessionId(2), &more(0))
        .expect_err("another chat's");
    assert!(other.starts_with("This chat has no such result"), "{other}");
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(30 * 60)).await;
    let late = rig.gws.read_on(SessionId(1), &more(0));
    assert_eq!(late.expect_err("not kept any more"), other);
}

/// A renewal is one POST to Google's sign-in host, and a huge answer is not
/// read to its end.
#[tokio::test]
async fn a_renewal_is_one_post_of_its_form() {
    let asked = |body: String| async move {
        let (ours, mut theirs) = tokio::io::duplex(1 << 20);
        let google = tokio::spawn(async move {
            let (mut request, mut part) = (Vec::new(), [0; 1024]);
            while !request.ends_with(b"grant_type=refresh_token") {
                let n = theirs.read(&mut part).await.expect("reads");
                assert!(n > 0, "the request ended early");
                request.extend_from_slice(&part[..n]);
            }
            let length = body.len();
            let answer = format!("HTTP/1.1 400 No\r\ncontent-length: {length}\r\n\r\n{body}");
            theirs.write_all(answer.as_bytes()).await.expect("writes");
            String::from_utf8(request).expect("text")
        });
        let answer = exchange(ours, "grant_type=refresh_token".into()).await;
        (google.await.expect("asked"), answer)
    };
    let (request, answer) = asked("{}".into()).await;
    assert!(request.starts_with("POST /token HTTP/1.1\r\n"), "{request}");
    let head = request.to_ascii_lowercase();
    assert!(
        head.contains("\r\nhost: oauth2.googleapis.com\r\n"),
        "{request}"
    );
    assert!(
        head.contains("\r\ncontent-type: application/x-www-form-urlencoded\r\n"),
        "{request}"
    );
    let answer = answer.expect("an answer");
    assert_eq!((answer.status, &answer.body[..]), (400, &b"{}"[..]));

    let (_, huge) = asked("x".repeat((64 << 10) + 1)).await;
    let why = huge.err().expect("too long");
    assert!(why.contains("oauth2.googleapis.com"), "{why}");
}
