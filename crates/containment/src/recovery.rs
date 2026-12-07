//! Recovery after a kernel restart.
//!
//! Recovery finds every session whose launch intent is durable but whose end
//! was not recorded as quiesced, whatever boundary it reached: intent only (the
//! registration was interrupted), registered, released, or previously found
//! unavailable. It ends each one by marker membership, which does not depend on
//! any process having been recorded, then records the outcome.
//!
//! Preconditions: the caller holds the kernel's exclusive lock on its data
//! directory, and runs recovery before admitting any launch. Marker directories
//! with no intent record (a crash between creating markers and recording the
//! intent, when nothing can have been spawned) are removed.

use std::collections::BTreeMap;
use std::fmt;

use crate::host::Host;
use crate::journal::{EndRecord, JournalError, JournalRecord, LaunchJournal, ProcessIdentity};
use crate::markers::{FileId, MarkerError, MarkerPair, MarkerStore};
use crate::session::SessionId;
use crate::terminate::{EndOutcome, EndPolicy, terminate};

/// How far a session had got, by its durable records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Intent recorded; registration never completed. No untrusted code ran.
    IntentOnly,
    /// The gate was registered, not released. No untrusted code ran.
    Registered(ProcessIdentity),
    /// The session's program was released.
    Released(ProcessIdentity),
    /// An earlier end found the session unavailable.
    PreviouslyUnavailable,
}

/// What recovery did for one session.
#[derive(Debug)]
pub enum RecoveryAction {
    /// Ended by marker membership; the outcome is recorded.
    Ended(Stage, EndOutcome),
    /// Its records are inconsistent (for example a registration with no
    /// intent); it stays unavailable.
    Inconsistent(&'static str),
    /// Its marker record cannot be used; it stays unavailable.
    BadMarkers(MarkerError),
    /// It had already quiesced; only its marker removal was outstanding.
    MarkersCleaned,
}

/// The result of recovery.
#[derive(Debug, Default)]
pub struct RecoveryReport {
    /// Each session that needed action.
    pub sessions: Vec<(SessionId, RecoveryAction)>,
    /// Marker directories removed because no intent named them.
    pub orphan_marker_dirs: Vec<String>,
}

impl RecoveryReport {
    /// True when every session recovered was shown quiesced.
    pub fn all_quiesced(&self) -> bool {
        self.sessions.iter().all(|(_, a)| match a {
            RecoveryAction::Ended(_, o) => o.is_quiesced(),
            RecoveryAction::MarkersCleaned => true,
            _ => false,
        })
    }
}

/// Recovery could not complete; the kernel must not admit sessions.
#[derive(Debug)]
pub enum RecoveryError {
    /// The journal could not be read or written.
    Journal(JournalError),
    /// The marker root could not be listed or cleaned.
    Markers(MarkerError),
}

impl fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Journal(e) => write!(f, "recovery journal failure: {e}"),
            Self::Markers(e) => write!(f, "recovery marker failure: {e}"),
        }
    }
}

impl std::error::Error for RecoveryError {}

#[derive(Default)]
struct Fold {
    intent: Option<((std::path::PathBuf, FileId), (std::path::PathBuf, FileId))>,
    registered: Option<ProcessIdentity>,
    released: bool,
    ended: Option<EndRecord>,
    markers_removed: bool,
    inconsistent: Option<&'static str>,
}

/// Recover every unfinished session. See the module documentation.
pub fn recover<H: Host, J: LaunchJournal>(
    host: &H,
    journal: &J,
    store: &MarkerStore,
    policy: &EndPolicy,
) -> Result<RecoveryReport, RecoveryError> {
    let records = journal.load().map_err(RecoveryError::Journal)?;
    let mut sessions: BTreeMap<SessionId, Fold> = BTreeMap::new();
    for r in records {
        let f = sessions.entry(r.session().clone()).or_default();
        match r {
            JournalRecord::Intent { allow, deny, .. } => {
                if f.intent.is_some() {
                    f.inconsistent = Some("second intent for one session");
                }
                f.intent = Some((allow, deny));
            }
            JournalRecord::Registered { root, .. } => {
                if f.intent.is_none() {
                    f.inconsistent = Some("registration without intent");
                }
                f.registered = Some(root);
            }
            JournalRecord::Released { .. } => {
                if f.registered.is_none() {
                    f.inconsistent = Some("release without registration");
                }
                f.released = true;
            }
            JournalRecord::Ended { outcome, .. } => f.ended = Some(outcome),
            JournalRecord::MarkersRemoved { .. } => f.markers_removed = true,
        }
    }

    let mut report = RecoveryReport::default();
    for (session, f) in &sessions {
        if let Some(why) = f.inconsistent {
            report
                .sessions
                .push((session.clone(), RecoveryAction::Inconsistent(why)));
            continue;
        }
        if f.ended == Some(EndRecord::Quiesced) {
            if !f.markers_removed {
                store.remove(session).map_err(RecoveryError::Markers)?;
                journal
                    .record(&JournalRecord::MarkersRemoved {
                        session: session.clone(),
                    })
                    .map_err(RecoveryError::Journal)?;
                report
                    .sessions
                    .push((session.clone(), RecoveryAction::MarkersCleaned));
            }
            continue;
        }
        let Some((allow, deny)) = &f.intent else {
            report.sessions.push((
                session.clone(),
                RecoveryAction::Inconsistent("records without intent"),
            ));
            continue;
        };
        let stage = match (f.ended.is_some(), f.registered, f.released) {
            (true, _, _) => Stage::PreviouslyUnavailable,
            (false, Some(r), true) => Stage::Released(r),
            (false, Some(r), false) => Stage::Registered(r),
            (false, None, _) => Stage::IntentOnly,
        };
        let pair = match MarkerPair::from_parts(allow.0.clone(), allow.1, deny.0.clone(), deny.1) {
            Ok(p) => p,
            Err(e) => {
                report
                    .sessions
                    .push((session.clone(), RecoveryAction::BadMarkers(e)));
                continue;
            }
        };
        // The previous kernel's children were re-parented to launchd, which
        // reaps them: there is no child of ours to reap.
        let outcome = terminate(host, &pair, None, policy);
        let rec = match &outcome {
            EndOutcome::Quiesced(_) => EndRecord::Quiesced,
            EndOutcome::Unavailable(u) => {
                EndRecord::Unavailable(format!("recovery: {:?}", u.reason))
            }
        };
        journal
            .record(&JournalRecord::Ended {
                session: session.clone(),
                outcome: rec,
            })
            .map_err(RecoveryError::Journal)?;
        if outcome.is_quiesced() {
            store.remove(session).map_err(RecoveryError::Markers)?;
            journal
                .record(&JournalRecord::MarkersRemoved {
                    session: session.clone(),
                })
                .map_err(RecoveryError::Journal)?;
        }
        report
            .sessions
            .push((session.clone(), RecoveryAction::Ended(stage, outcome)));
    }

    for dir in store.sessions_on_disk().map_err(RecoveryError::Markers)? {
        let known = SessionId::new(dir.clone())
            .ok()
            .is_some_and(|s| sessions.contains_key(&s));
        if !known {
            if let Ok(s) = SessionId::new(dir.clone()) {
                store.remove(&s).map_err(RecoveryError::Markers)?;
            } else {
                std::fs::remove_dir_all(store.root().join(&dir))
                    .map_err(|e| RecoveryError::Markers(MarkerError::Io("remove orphan", e)))?;
            }
            report.orphan_marker_dirs.push(dir);
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::MemJournal;
    use crate::terminate::Unavailable;
    use crate::testutil::{Behaviour, FakeHost, TempDir};
    use std::time::Duration;

    fn policy() -> EndPolicy {
        EndPolicy {
            deadline: Duration::from_millis(300),
            round_pause: Duration::ZERO,
            ..EndPolicy::default()
        }
    }

    fn sid(s: &str) -> SessionId {
        SessionId::new(s).unwrap()
    }

    #[test]
    fn interrupted_launches_at_every_stage_are_ended_and_recorded() {
        let t = TempDir::new("recover");
        let store = MarkerStore::open(t.path().join("m")).unwrap();
        let j = MemJournal::new();
        let h = FakeHost::new(1000);
        let root = ProcessIdentity {
            pid: 9,
            pidversion: 1,
            uniqueid: 1,
        };
        for (name, registered, released) in [
            ("intent", false, false),
            ("reg", true, false),
            ("rel", true, true),
        ] {
            let s = sid(name);
            let pair = store.create(&s).unwrap();
            j.record(&JournalRecord::intent(&s, &pair)).unwrap();
            if registered {
                j.record(&JournalRecord::Registered {
                    session: s.clone(),
                    root,
                })
                .unwrap();
            }
            if released {
                j.record(&JournalRecord::Released { session: s.clone() })
                    .unwrap();
            }
        }
        // A member left running by the crashed kernel (the fake host matches any
        // pair, which is fine here: one session is checked at a time).
        h.spawn_member(Behaviour::Fork { remaining: 3 });
        // Markers created, crash before intent: an orphan.
        store.create(&sid("orphan")).unwrap();

        let r = recover(&h, &j, &store, &policy()).unwrap();
        assert!(r.all_quiesced(), "{r:?}");
        let stages: Vec<_> = r
            .sessions
            .iter()
            .map(|(s, a)| match a {
                RecoveryAction::Ended(st, _) => (s.as_str().to_string(), *st),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            stages,
            vec![
                ("intent".to_string(), Stage::IntentOnly),
                ("reg".to_string(), Stage::Registered(root)),
                ("rel".to_string(), Stage::Released(root)),
            ]
        );
        assert_eq!(r.orphan_marker_dirs, vec!["orphan"]);
        assert!(store.sessions_on_disk().unwrap().is_empty());
        assert_eq!(h.live_members(), 0);

        // A second recovery has nothing to do.
        let r2 = recover(&h, &j, &store, &policy()).unwrap();
        assert!(r2.sessions.is_empty() && r2.orphan_marker_dirs.is_empty());
    }

    #[test]
    fn missing_marker_keeps_the_session_unavailable() {
        let t = TempDir::new("recover");
        let store = MarkerStore::open(t.path().join("m")).unwrap();
        let j = MemJournal::new();
        let h = FakeHost::new(1000);
        let s = sid("a");
        let pair = store.create(&s).unwrap();
        j.record(&JournalRecord::intent(&s, &pair)).unwrap();
        std::fs::remove_file(pair.allow()).unwrap();
        let r = recover(&h, &j, &store, &policy()).unwrap();
        assert!(!r.all_quiesced());
        match &r.sessions[0].1 {
            RecoveryAction::Ended(
                Stage::IntentOnly,
                EndOutcome::Unavailable(Unavailable { reason, .. }),
            ) => {
                assert!(matches!(
                    reason,
                    crate::terminate::UnavailableReason::Marker(_)
                ));
            }
            other => panic!("{other:?}"),
        }
        // The markers stay, and the next recovery tries again.
        assert_eq!(store.sessions_on_disk().unwrap(), vec!["a"]);
        let r2 = recover(&h, &j, &store, &policy()).unwrap();
        assert!(matches!(
            r2.sessions[0].1,
            RecoveryAction::Ended(Stage::PreviouslyUnavailable, _)
        ));
    }

    #[test]
    fn inconsistent_records_are_reported_not_guessed() {
        let t = TempDir::new("recover");
        let store = MarkerStore::open(t.path().join("m")).unwrap();
        let j = MemJournal::new();
        let h = FakeHost::new(1000);
        j.record(&JournalRecord::Released { session: sid("x") })
            .unwrap();
        let r = recover(&h, &j, &store, &policy()).unwrap();
        assert!(matches!(r.sessions[0].1, RecoveryAction::Inconsistent(_)));
        assert!(!r.all_quiesced());
    }

    #[test]
    fn journal_failure_stops_recovery() {
        let t = TempDir::new("recover");
        let store = MarkerStore::open(t.path().join("m")).unwrap();
        let j = MemJournal::new();
        let s = sid("a");
        let pair = store.create(&s).unwrap();
        j.record(&JournalRecord::intent(&s, &pair)).unwrap();
        j.fail_next(1);
        assert!(matches!(
            recover(&FakeHost::new(100), &j, &store, &policy()),
            Err(RecoveryError::Journal(_))
        ));
    }
}
