//! The same driver running Codex's admitted seam: the driver is shared
//! between harnesses (harness design section 3.4), so a Codex instance is
//! driven by the code that drives Claude Code, with only the seam opened
//! for it differing. Over real pipes, with a scripted Codex app-server on
//! the other end and a recording kernel.

use std::io::Write;
use std::sync::Arc;

use mitzo_claude_driver::{Driver, DriverConfig, InstanceIo};
use mitzo_codex_adapter::CodexAdapter;
use mitzo_harness::{HarnessAdapter, LaunchPlan, SavedState};
use mitzo_kernel::ids::TurnId;
use mitzo_kernel::ports::{Delivery, Dest, HarnessAction, HarnessEvent, Outbound, Transport};
use mitzo_kernel::record::ContentKind;
use serde_json::{Value, json};

mod common;

use common::{Kernel, S, Written};

const T: TurnId = TurnId(0x00112233_44556677_8899aabb_ccddeeff);
const T2: TurnId = TurnId(0xffeeddcc_bbaa9988_77665544_33221100);
const THREAD: &str = "thr-1";

fn plan(resume: Option<&str>) -> LaunchPlan {
    LaunchPlan {
        argv: vec!["/codex".into(), "app-server".into()],
        env: vec![],
        cwd: "/".into(),
        files: vec![],
        tools: vec![],
        in_band: vec![],
        instructions: Some("Be brief.".into()),
        resume: resume.map(|t| SavedState {
            harness_session: t.into(),
        }),
    }
}

struct Codex {
    driver: Driver,
    kernel: Arc<Kernel>,
    out: std::io::PipeWriter,
    written: Written,
}

impl Codex {
    /// An instance of `plan` driven through Codex's seam, its handshake
    /// complete.
    fn ready(plan: LaunchPlan) -> Self {
        let kernel = Arc::new(Kernel::default());
        let cfg = DriverConfig::with_opener(
            plan,
            Arc::new(|plan, transport, limits| {
                Box::new(CodexAdapter::open(plan, transport, limits)) as Box<dyn HarnessAdapter>
            }),
        );
        let driver = Driver::new(cfg, kernel.clone());
        let (read, out) = std::io::pipe().unwrap();
        let written = Written::default();
        driver.attach(
            S,
            common::I,
            InstanceIo {
                stdin: Box::new(written.clone()),
                stdout: Box::new(read),
                pid: None,
            },
        );
        let mut c = Codex {
            driver,
            kernel,
            out,
            written,
        };
        let init = c.written.wrote(|l| l["method"] == "initialize");
        c.say(json!({"id": init["id"], "result": {
            "userAgent": "fake", "codexHome": "/h", "platformFamily": "unix", "platformOs": "macos"
        }}));
        let open = c
            .written
            .wrote(|l| l["method"] == "thread/start" || l["method"] == "thread/resume");
        c.say(json!({"id": open["id"], "result": {
            "thread": {
                "id": THREAD, "sessionId": THREAD, "cwd": "/w", "ephemeral": false,
                "modelProvider": "mitzo-relay", "preview": "", "projectId": null,
                "cliVersion": "0.171.0", "createdAt": 1, "updatedAt": 1, "source": "appServer",
                "status": {"type": "idle"}, "turns": []
            },
            "model": "m", "modelProvider": "mitzo-relay", "cwd": "/w",
            "approvalPolicy": "untrusted", "approvalsReviewer": "user",
            "sandbox": {"type": "dangerFullAccess"}
        }}));
        assert_eq!(c.kernel.event(1), HarnessEvent::Ready);
        c.kernel
            .until("transport ready", |r| r.ready.contains(&S).then_some(()));
        c
    }

    fn say(&mut self, v: Value) {
        writeln!(self.out, "{v}").unwrap();
        self.out.flush().unwrap();
    }

    fn note(&mut self, method: &str, params: Value) {
        self.say(json!({"method": method, "params": params}));
    }

    fn send(&self, action: HarnessAction) -> Delivery {
        self.driver
            .transport()
            .try_send(S, &Dest::Harness, &Outbound::Harness(action))
    }
}

fn turn(status: &str) -> Value {
    json!({"id": "t-1", "items": [], "status": status})
}

#[test]
fn a_codex_turn_runs_end_to_end_by_the_kernels_identifier() {
    let mut c = Codex::ready(plan(None));
    let open = c.written.wrote(|l| l["method"] == "thread/start");
    assert_eq!(open["params"]["developerInstructions"], "Be brief.");
    assert_eq!(open["params"]["approvalPolicy"], "untrusted");

    // A steer with no turn running is never written: positive evidence it
    // will not run (row T9b), as for Claude Code.
    assert_eq!(
        c.send(HarnessAction::Steer {
            steer: T2,
            frames: vec!["too soon".into()]
        }),
        Delivery::Sent
    );
    assert_eq!(c.kernel.event(2), HarnessEvent::InputRefused { input: T2 });

    let frames = vec!["first frame".to_string(), "second".to_string()];
    assert_eq!(
        c.send(HarnessAction::Prompt {
            input: T,
            frames: frames.clone()
        }),
        Delivery::Sent
    );
    let start = c.written.wrote(|l| l["method"] == "turn/start");
    assert_eq!(start["params"]["clientUserMessageId"], T.hex());
    assert_eq!(start["params"]["threadId"], THREAD);
    assert_eq!(
        start["params"]["input"],
        json!([{"type": "text", "text": "first frame"}, {"type": "text", "text": "second"}])
    );
    c.say(json!({"id": start["id"], "result": {"turn": turn("inProgress")}}));
    c.note(
        "turn/started",
        json!({"threadId": THREAD, "turn": turn("inProgress")}),
    );
    c.note(
        "item/completed",
        json!({"threadId": THREAD, "turnId": "t-1", "completedAtMs": 1,
               "item": {"type": "agentMessage", "id": "msg_1", "text": "hello back"}}),
    );
    c.note(
        "turn/completed",
        json!({"threadId": THREAD, "turn": turn("completed")}),
    );
    c.kernel.until("the turn's result", |r| {
        r.events
            .iter()
            .any(|(_, _, e)| matches!(e, HarnessEvent::TurnResult { .. }))
            .then_some(())
    });
    let events = c.kernel.events();
    assert!(events.contains(&HarnessEvent::TurnAnnounced), "{events:?}");
    assert!(
        events.contains(&HarnessEvent::Content {
            kind: ContentKind::Output,
            text: "hello back".into()
        }),
        "{events:?}"
    );
    assert_eq!(
        events.last(),
        Some(&HarnessEvent::TurnResult {
            input: T,
            is_error: false
        })
    );
}

#[test]
fn a_resume_plan_resumes_its_thread_with_the_gate_settings() {
    let c = Codex::ready(plan(Some(THREAD)));
    let open = c.written.wrote(|l| l["method"] == "thread/resume");
    assert_eq!(open["params"]["threadId"], THREAD);
    assert_eq!(open["params"]["approvalPolicy"], "untrusted");
    assert_eq!(open["params"]["sandbox"], "danger-full-access");
    assert_eq!(open["params"]["developerInstructions"], "Be brief.");
    assert!(
        !c.written
            .lines()
            .iter()
            .any(|l| l["method"] == "thread/start")
    );
}
