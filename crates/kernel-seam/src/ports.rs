//! The kernel's ports and its storage, each use of them asked of the judge.

use std::collections::BTreeSet;
use std::io;

use mitzo_journal::{FlushStamp, Storage, StorageDevice};
use mitzo_kernel::Ports;
use mitzo_kernel::ids::{InstanceNo, Position, ProviderName, SessionId};
use mitzo_kernel::op::ConnectionId;
use mitzo_kernel::ports::{
    Account, Backend, BackendError, ContainOutcome, CredentialBlock, Custodian, Delivery, Dest,
    IssueError, IssueRequest, Outbound, RandomSource, RandomUnavailable, Secret, SelfTestReport,
    StatusError, StepObserver, Transport,
};
use mitzo_kernel::record::{Digest, LaunchParams, Step};

use crate::pipe::Pipe;
use crate::wire::{
    Answered, Ask, Bytes, Deliver, IssueAnswer, Outcome, SelfTest, Stamp, StatusAnswer, action,
    credential,
};

/// Every port of the kernel, on `pipe`.
pub fn all(pipe: &Pipe) -> Ports {
    Ports {
        backend: Box::new(PipeBackend {
            pipe: pipe.clone(),
            kind: pipe.ask(&Ask::BackendKind),
        }),
        observer: Box::new(PipeObserver(pipe.clone())),
        transport: Box::new(PipeTransport(pipe.clone())),
        random: Box::new(PipeRandom(pipe.clone())),
        custodian: Box::new(PipeCustodian(pipe.clone())),
    }
}

// ---- Storage --------------------------------------------------------------

/// The judge's directory of devices.
#[derive(Debug, Clone)]
pub struct PipeStorage(Pipe);

impl PipeStorage {
    /// The directory behind `pipe`.
    pub fn new(pipe: Pipe) -> Self {
        Self(pipe)
    }

    fn io<T: serde::de::DeserializeOwned>(&self, ask: &Ask<'_>) -> io::Result<T> {
        io_answer(&self.0, ask)
    }

    fn device(&self, device: u64, read_only: bool) -> PipeDevice {
        PipeDevice {
            pipe: self.0.clone(),
            device,
            read_only,
        }
    }
}

fn io_answer<T: serde::de::DeserializeOwned>(pipe: &Pipe, ask: &Ask<'_>) -> io::Result<T> {
    pipe.ask::<Answered<T>>(ask)
        .into_result()
        .map_err(io::Error::other)
}

impl Storage for PipeStorage {
    type Device = PipeDevice;

    fn list(&mut self) -> io::Result<Vec<String>> {
        self.io(&Ask::StorageList)
    }

    fn create(&mut self, name: &str) -> io::Result<PipeDevice> {
        let device = self.io(&Ask::StorageCreate { name })?;
        Ok(self.device(device, false))
    }

    fn open(&mut self, name: &str) -> io::Result<PipeDevice> {
        let device = self.io(&Ask::StorageOpen { name })?;
        Ok(self.device(device, false))
    }

    fn open_read_only(&mut self, name: &str) -> io::Result<PipeDevice> {
        let device = self.io(&Ask::StorageOpenReadOnly { name })?;
        Ok(self.device(device, true))
    }

    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.io(&Ask::StorageRename { from, to })
    }

    fn remove(&mut self, name: &str) -> io::Result<()> {
        self.io(&Ask::StorageRemove { name })
    }

    fn sync(&mut self) -> io::Result<()> {
        self.io(&Ask::StorageSync)
    }
}

/// One of the judge's devices, by the number the judge gave it: a name can
/// change under an open device.
#[derive(Debug)]
pub struct PipeDevice {
    pipe: Pipe,
    device: u64,
    read_only: bool,
}

impl PipeDevice {
    /// As the journal's own devices do: what was opened to be read is never
    /// written or flushed.
    fn refuse_if_read_only(&self) -> io::Result<()> {
        if self.read_only {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "device opened read-only",
            ));
        }
        Ok(())
    }
}

impl StorageDevice for PipeDevice {
    fn write(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        self.refuse_if_read_only()?;
        io_answer(
            &self.pipe,
            &Ask::DeviceWrite {
                device: self.device,
                offset,
                bytes: Bytes::of(bytes),
            },
        )
    }

    fn flush(&mut self) -> io::Result<FlushStamp> {
        self.refuse_if_read_only()?;
        let stamp: Stamp = io_answer(
            &self.pipe,
            &Ask::DeviceFlush {
                device: self.device,
            },
        )?;
        Ok(stamp.into_stamp())
    }

    fn read(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let bytes: Bytes = io_answer(
            &self.pipe,
            &Ask::DeviceRead {
                device: self.device,
                offset,
                len: buf.len() as u64,
            },
        )?;
        let bytes = bytes.into_vec().map_err(io::Error::other)?;
        let into = buf
            .get_mut(..bytes.len())
            .ok_or_else(|| io::Error::other("the judge answered more bytes than were asked"))?;
        into.copy_from_slice(&bytes);
        Ok(bytes.len())
    }

    fn length(&mut self) -> io::Result<u64> {
        io_answer(
            &self.pipe,
            &Ask::DeviceLength {
                device: self.device,
            },
        )
    }

    fn is_read_only(&self) -> bool {
        self.read_only
    }
}

// ---- The backend ----------------------------------------------------------

#[derive(Debug)]
struct PipeBackend {
    pipe: Pipe,
    kind: String,
}

impl Backend for PipeBackend {
    fn kind(&self) -> &str {
        &self.kind
    }

    fn self_test(&mut self, quarantined: &[String]) -> SelfTestReport {
        let report: SelfTest = self.pipe.ask(&Ask::SelfTest { quarantined });
        SelfTestReport {
            passed: report.passed,
            unbound: report.unbound,
        }
    }

    fn reserve(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        quarantined: &[String],
    ) -> Result<LaunchParams, BackendError> {
        self.pipe
            .ask::<Answered<LaunchParams>>(&Ask::Reserve {
                session,
                instance,
                quarantined,
            })
            .into_result()
            .map_err(BackendError)
    }

    fn largest_launch(&self) -> LaunchParams {
        self.pipe.ask(&Ask::LargestLaunch)
    }

    fn unreserve(&mut self, params: &LaunchParams) {
        self.pipe.ask(&Ask::Unreserve { params })
    }

    fn launch(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        params: &LaunchParams,
        credentials: &[CredentialBlock],
        write_roots: &BTreeSet<String>,
        instructions: Digest,
    ) {
        self.pipe.ask(&Ask::Launch {
            session,
            instance,
            params,
            credentials: credentials.iter().map(credential).collect(),
            write_roots,
            instructions,
        })
    }

    fn reenrol(&mut self, session: SessionId, instance: InstanceNo, block: &CredentialBlock) {
        self.pipe.ask(&Ask::Reenrol {
            session,
            instance,
            credential: credential(block),
        })
    }

    fn stop(&mut self, session: SessionId, instance: InstanceNo) {
        self.pipe.ask(&Ask::Stop { session, instance })
    }

    fn recover(
        &mut self,
        session: SessionId,
        instance: InstanceNo,
        params: &LaunchParams,
    ) -> ContainOutcome {
        self.pipe
            .ask::<Outcome>(&Ask::Recover {
                session,
                instance,
                params,
            })
            .into_outcome()
    }

    fn cleanup(&mut self, session: SessionId, instance: InstanceNo) -> Result<(), BackendError> {
        self.pipe
            .ask::<Answered<()>>(&Ask::Cleanup { session, instance })
            .into_result()
            .map_err(BackendError)
    }

    fn release(&mut self, params: &LaunchParams) {
        self.pipe.ask(&Ask::Release { params })
    }

    fn kill_all(&mut self) {
        self.pipe.ask(&Ask::KillAll)
    }
}

// ---- The rest -------------------------------------------------------------

/// The judge reads what is durable from the storage, never from the kernel's
/// own account of it, so only the fail-stop notice is passed on.
#[derive(Debug)]
struct PipeObserver(Pipe);

impl StepObserver for PipeObserver {
    fn durable(&mut self, _: Position, _: &Step) {}

    fn storage_failed(&mut self, sessions: &[SessionId]) {
        self.0.ask(&Ask::StorageFailed { sessions })
    }
}

#[derive(Debug)]
struct PipeTransport(Pipe);

impl Transport for PipeTransport {
    fn try_send(&mut self, session: SessionId, dest: &Dest, outbound: &Outbound) -> Delivery {
        let delivered = self.0.ask(&Ask::Send {
            session,
            dest,
            action: action(outbound),
        });
        match delivered {
            Deliver::Sent => Delivery::Sent,
            Deliver::Full => Delivery::Full,
        }
    }

    fn drop_connection(&mut self, provider: &ProviderName, connection: ConnectionId) {
        self.0.ask(&Ask::DropConnection {
            provider,
            connection,
        })
    }
}

#[derive(Debug)]
struct PipeRandom(Pipe);

impl RandomSource for PipeRandom {
    fn draw(&mut self) -> Result<[u8; 16], RandomUnavailable> {
        let bytes: Option<[u8; 16]> = self.0.ask(&Ask::Draw);
        bytes.ok_or(RandomUnavailable)
    }
}

#[derive(Debug)]
struct PipeCustodian(Pipe);

impl Custodian for PipeCustodian {
    fn labels(&mut self) -> Result<BTreeSet<String>, StatusError> {
        self.0
            .ask::<Answered<BTreeSet<String>>>(&Ask::AccountLabels)
            .into_result()
            .map_err(StatusError)
    }

    fn status(&mut self, label: &str) -> Result<Account, StatusError> {
        self.0
            .ask::<Answered<StatusAnswer>>(&Ask::AccountStatus { label })
            .into_result()
            .map(StatusAnswer::into_account)
            .map_err(StatusError)
    }

    fn issue(&mut self, request: &IssueRequest) -> Result<CredentialBlock, IssueError> {
        let answer = self.0.ask(&Ask::CredentialIssue {
            label: &request.label,
            profile: request.profile,
            session: request.session,
            instance: request.instance,
            scope: request.scope.as_ref(),
        });
        match answer {
            IssueAnswer::Block {
                profile,
                kind,
                expiry,
                metadata,
                credential,
                value,
            } => Ok(CredentialBlock {
                profile,
                kind,
                expiry,
                metadata,
                credential,
                value: Secret::new(value),
            }),
            IssueAnswer::Refused { reason } => Err(IssueError::Refused(reason)),
            IssueAnswer::Unavailable { detail } => Err(IssueError::Unavailable(detail)),
        }
    }
}

#[cfg(test)]
mod tests {
    use mitzo_kernel::ports::CredentialProfile;

    use super::*;
    use crate::pipe::tests::scripted;

    #[test]
    fn a_device_opened_to_be_read_is_never_written_or_flushed() {
        let (pipe, written) = scripted(r#"{"answer": {"ok": 4}}"#);
        let mut device = PipeStorage::new(pipe).open_read_only("log").unwrap();
        assert!(device.is_read_only());
        for refused in [device.write(0, b"x"), device.flush().map(|_| ())] {
            assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        }
        // The judge is told that it is opened to be read, and asked no more.
        let ask = r#"{"ask":{"name":"log","port":"storage_open_read_only"}}"#;
        assert_eq!(written.lines(), [ask]);
    }

    #[test]
    fn a_read_takes_what_was_asked_for_and_no_more() {
        let (pipe, _) = scripted(
            r#"{"answer": {"ok": 4}}
            {"answer": {"ok": {"len": 2, "hex": "ab"}}}
            {"answer": {"ok": {"len": 5, "hex": ""}}}
            {"answer": {"error": "the disk is gone"}}"#,
        );
        let mut device = PipeStorage::new(pipe).open("log").unwrap();
        let mut buf = [7; 4];
        assert_eq!(device.read(0, &mut buf).unwrap(), 2);
        assert_eq!(buf, [0xab, 0, 7, 7]);
        assert!(device.read(0, &mut buf).is_err(), "more than was asked for");
        let why = device.read(0, &mut buf).unwrap_err();
        assert_eq!(why.to_string(), "the disk is gone");
    }

    #[test]
    fn a_block_is_what_the_judge_made_it() {
        let block = serde_json::json!({ "profile": "github", "kind": "k", "expiry": 9,
            "metadata": { "a": "b" }, "credential": format!("{:032x}", 10), "value": "v" });
        let answer = serde_json::json!({ "answer": { "block": block } });
        let (pipe, _) = scripted(&answer.to_string());
        let request = IssueRequest {
            label: "account".to_owned(),
            profile: CredentialProfile::Model,
            session: SessionId(1),
            instance: InstanceNo(1),
            scope: None,
        };
        // The kernel asked for another profile, and has to notice.
        let issued = PipeCustodian(pipe).issue(&request).unwrap();
        assert_eq!(credential(&issued), block);
    }
}
