//! Relay ports and their quarantine (kernel-v1 r19 section 3.5; rows S1, S5,
//! S8 and step R1): the reservation half of the kernel's macOS `Backend`.
//!
//! A session's processes may connect to one loopback port, its relay's. While
//! a process of that launch could still be alive, no other session's relay may
//! be given that port, in any epoch. The kernel decides which ports are
//! quarantined (every port recorded for a launch not recorded quiesced, from
//! its durable log) and passes them here as reservation strings: exactly the
//! decimal port, `"40123"`. The kernel's log stays the source of truth: this
//! type keeps only the sockets that hold the ports and a cumulative set of
//! every port it has been passed as quarantined, held or not (one another
//! program took is in the set but not held). A later list adds to the set and
//! never replaces it; only [`RelayPorts::release`] removes a port.
//!
//! - [`RelayPorts::rebind`] (step R1, before any session opens): bind every
//!   quarantined port again, on loopback, **without listening**, and hold it.
//!   A process of an abandoned launch that dials its old relay then never
//!   connects (on Linux it is refused at once; on macOS the dial times out),
//!   and no program, including a later relay, can be given the port.
//!   The ports that another program had already taken are returned, so the
//!   kernel can report them with the self-test result; they are never handed
//!   out here either.
//! - [`RelayPorts::reserve`] (rows S1 and S8): bind a fresh loopback port for a
//!   relay, never one in the quarantine.
//! - [`RelayPorts::release`] (row S5, once the launch is recorded quiesced):
//!   drop the hold on a port.
//! - [`RelayPorts::is_quarantined`]: the gated launch refuses a profile whose
//!   relay port is quarantined.
//!
//! Unsafe code is allowed in this module only for `socket`, `fcntl`,
//! `setsockopt`, `bind`, `getsockname` and `listen` on a descriptor it owns:
//! the standard library cannot bind a TCP socket without also listening on it.
#![allow(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

/// Why a port could not be reserved.
#[derive(Debug)]
pub enum PortError {
    /// Binding a fresh loopback port failed.
    Bind(io::Error),
    /// The system kept offering quarantined ports.
    Exhausted,
}

impl fmt::Display for PortError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bind(e) => write!(f, "binding a relay port failed: {e}"),
            Self::Exhausted => write!(f, "no relay port outside the quarantine was offered"),
        }
    }
}

impl std::error::Error for PortError {}

/// Parse a reservation string: exactly a decimal port, 1 to 65535.
pub fn parse_reservation(s: &str) -> Option<u16> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0'))
    {
        return None;
    }
    s.parse::<u16>().ok().filter(|p| *p != 0)
}

/// The reservation string for a port.
pub fn reservation(port: u16) -> String {
    port.to_string()
}

/// Relay ports held for the quarantine. See the module documentation.
#[derive(Debug, Default)]
pub struct RelayPorts {
    /// Quarantined ports this process holds bound and not listening.
    held: BTreeMap<u16, OwnedFd>,
    /// Every port the kernel has passed as quarantined, held or not. The set
    /// is cumulative: a later list adds to it and never replaces it, so a
    /// port leaves it only through [`RelayPorts::release`].
    quarantine: BTreeSet<u16>,
}

impl RelayPorts {
    /// Nothing held.
    pub fn new() -> Self {
        Self::default()
    }

    /// Step R1: bind every quarantined port again without listening, and hold
    /// it. Returns the reservations that could not be bound (another program
    /// holds the port, or the string is not a port); those stay quarantined.
    pub fn rebind(&mut self, quarantined: &[String]) -> Vec<String> {
        let mut unbound = Vec::new();
        for r in quarantined {
            let Some(port) = parse_reservation(r) else {
                unbound.push(r.clone());
                continue;
            };
            self.quarantine.insert(port);
            if self.held.contains_key(&port) {
                continue;
            }
            match hold(port) {
                Ok(fd) => {
                    self.held.insert(port, fd);
                }
                Err(_) => unbound.push(r.clone()),
            }
        }
        unbound
    }

    /// Rows S1 and S8: bind a fresh loopback port for a relay, outside
    /// `quarantined`, and return its listener. The relay serves on it.
    pub fn reserve(&mut self, quarantined: &[String]) -> Result<TcpListener, PortError> {
        self.quarantine
            .extend(quarantined.iter().filter_map(|r| parse_reservation(r)));
        // The system will not offer a port this process holds, but a
        // quarantined port another program held may have been freed since.
        // So the fresh port is bound without listening and checked first:
        // a quarantined offer is kept exactly as bound, which is the hold,
        // and never listens, since a listener, even briefly, would let an
        // abandoned process complete a connection to it. Only a port outside
        // the quarantine starts listening.
        for _ in 0..64 {
            let fd = hold(0).map_err(PortError::Bind)?;
            let port = local_port(&fd).map_err(PortError::Bind)?;
            if self.quarantine.contains(&port) {
                self.held.insert(port, fd);
                continue;
            }
            // SAFETY: `listen` on a bound descriptor this function owns.
            if unsafe { libc::listen(fd.as_raw_fd(), libc::SOMAXCONN) } != 0 {
                return Err(PortError::Bind(io::Error::last_os_error()));
            }
            return Ok(TcpListener::from(fd));
        }
        Err(PortError::Exhausted)
    }

    /// Whether `port` is in the quarantine (cumulative; see
    /// [`RelayPorts::release`]).
    pub fn is_quarantined(&self, port: u16) -> bool {
        self.quarantine.contains(&port)
    }

    /// Whether this process holds `port` bound for the quarantine.
    pub fn holds(&self, port: u16) -> bool {
        self.held.contains_key(&port)
    }

    /// Row S5: the launch that owned `reservation` is recorded quiesced; stop
    /// holding its port. An unknown or malformed reservation is ignored.
    pub fn release(&mut self, reservation: &str) {
        if let Some(port) = parse_reservation(reservation) {
            self.held.remove(&port);
            self.quarantine.remove(&port);
        }
    }
}

/// The port a bound descriptor has, listening or not.
fn local_port(fd: &OwnedFd) -> io::Result<u16> {
    // SAFETY: `getsockname` into a zeroed sockaddr_in with its size passed,
    // on a descriptor the caller owns.
    unsafe {
        let mut sa: libc::sockaddr_in = std::mem::zeroed();
        let mut len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
        if libc::getsockname(
            fd.as_raw_fd(),
            (&mut sa as *mut libc::sockaddr_in).cast(),
            &mut len,
        ) != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(u16::from_be(sa.sin_port))
    }
}

/// Bind `127.0.0.1:port` without listening (port 0: a port the system
/// chooses): a dial to it never connects (refused on Linux, timed out on
/// macOS), and no other socket can bind it. The descriptor is close-on-exec.
/// On macOS, `SO_REUSEADDR` lets the bind succeed while the dead relay's
/// connections linger in TIME_WAIT; there it never lets another socket share
/// the port.
fn hold(port: u16) -> io::Result<OwnedFd> {
    // SAFETY: plain socket calls on a descriptor owned from creation; the
    // sockaddr_in is fully initialised and its size passed.
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = OwnedFd::from_raw_fd(fd);
        // Close-on-exec, checked: a child that inherited the bound socket
        // could listen on the quarantined port. (macOS has no SOCK_CLOEXEC.)
        if libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) != 0 {
            return Err(io::Error::last_os_error());
        }
        // macOS only: there it bypasses TIME_WAIT and nothing else. On Linux
        // two sockets with SO_REUSEADDR may share a port while neither
        // listens, so another reusing socket could bind the held port and
        // listen; without it the hold is exclusive, and a port still in
        // TIME_WAIT is reported unbound (it stays quarantined: fail safe).
        #[cfg(target_os = "macos")]
        {
            let one: libc::c_int = 1;
            if libc::setsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_REUSEADDR,
                (&one as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            ) != 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        let mut sa: libc::sockaddr_in = std::mem::zeroed();
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            sa.sin_len = std::mem::size_of::<libc::sockaddr_in>() as u8;
        }
        sa.sin_family = libc::AF_INET as libc::sa_family_t;
        sa.sin_port = port.to_be();
        sa.sin_addr = libc::in_addr {
            s_addr: u32::from(Ipv4Addr::LOCALHOST).to_be(),
        };
        if libc::bind(
            fd.as_raw_fd(),
            (&sa as *const libc::sockaddr_in).cast(),
            std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
        ) != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(fd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;

    #[test]
    fn reservations_are_exactly_decimal_ports() {
        assert_eq!(parse_reservation("40123"), Some(40123));
        assert_eq!(parse_reservation("1"), Some(1));
        for bad in ["", "0", "65536", "040123", "+1", " 1", "relay:1", "1.0"] {
            assert_eq!(parse_reservation(bad), None, "{bad:?}");
        }
        assert_eq!(reservation(40123), "40123");
    }

    /// A free loopback port, released before use (a test may race another
    /// program for it; the assertions allow for that only where noted).
    fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    #[test]
    fn a_rebound_port_refuses_connections_and_is_never_offered() {
        let p = free_port();
        let mut ports = RelayPorts::new();
        let unbound = ports.rebind(&[reservation(p), "nonsense".into()]);
        if unbound.contains(&reservation(p)) {
            eprintln!("port {p} was taken between probing and rebinding; skipping");
            return;
        }
        assert_eq!(unbound, vec!["nonsense".to_string()]);
        assert!(ports.holds(p) && ports.is_quarantined(p));
        // Held, not listening: a dial never connects (refused on Linux; on
        // macOS it times out, so the dial is bounded) ...
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], p));
        let r = TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(2));
        assert!(
            matches!(
                r.as_ref().map_err(io::Error::kind),
                Err(io::ErrorKind::ConnectionRefused | io::ErrorKind::TimedOut)
            ),
            "{r:?}"
        );
        // ... and no listener can take it.
        assert!(TcpListener::bind(("127.0.0.1", p)).is_err());
        // A reservation is never the quarantined port.
        for _ in 0..16 {
            let l = ports.reserve(&[reservation(p)]).unwrap();
            assert_ne!(l.local_addr().unwrap().port(), p);
        }
        // Rebinding again is idempotent.
        assert!(ports.rebind(&[reservation(p)]).is_empty());
        // Released: no longer held or quarantined, and bindable again.
        ports.release(&reservation(p));
        assert!(!ports.holds(p) && !ports.is_quarantined(p));
        assert!(TcpListener::bind(("127.0.0.1", p)).is_ok());
    }

    #[test]
    fn a_system_chosen_hold_has_a_port_and_never_connects() {
        let fd = hold(0).unwrap();
        let p = local_port(&fd).unwrap();
        assert_ne!(p, 0);
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], p));
        let r = TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(2));
        assert!(
            matches!(
                r.as_ref().map_err(io::Error::kind),
                Err(io::ErrorKind::ConnectionRefused | io::ErrorKind::TimedOut)
            ),
            "{r:?}"
        );
    }

    #[test]
    fn a_reserved_port_listens() {
        let mut ports = RelayPorts::new();
        let l = ports.reserve(&[]).unwrap();
        let addr = l.local_addr().unwrap();
        assert!(addr.ip().is_loopback() && addr.port() != 0);
        assert!(TcpStream::connect(addr).is_ok());
    }

    #[test]
    fn a_port_another_program_holds_is_reported_unbound_and_stays_quarantined() {
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let p = other.local_addr().unwrap().port();
        let mut ports = RelayPorts::new();
        assert_eq!(ports.rebind(&[reservation(p)]), vec![reservation(p)]);
        assert!(!ports.holds(p) && ports.is_quarantined(p));
        drop(other);
        // Freed by the other program: still never reserved.
        for _ in 0..16 {
            let l = ports.reserve(&[]).unwrap();
            assert_ne!(l.local_addr().unwrap().port(), p);
        }
    }
}
