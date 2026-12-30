//! What the kernel's process does to itself before it holds a credential.

use std::io;

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

/// Makes sure that this process, and every one it starts, never writes a
/// core dump: its memory can hold a credential (section 4.3, `ENROL-key`).
/// The limit cannot be raised again.
pub fn no_core_dumps() -> io::Result<()> {
    let none = Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    setrlimit(Resource::Core, none)?;
    if getrlimit(Resource::Core) == none {
        Ok(())
    } else {
        Err(io::Error::other("the limit on core dumps did not hold"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_holds_and_cannot_be_raised() {
        no_core_dumps().unwrap();
        // Setting it again is no error.
        no_core_dumps().unwrap();
        let more = Rlimit {
            current: Some(1),
            maximum: Some(0),
        };
        assert!(setrlimit(Resource::Core, more).is_err());
        assert_eq!(getrlimit(Resource::Core).current, Some(0));
    }
}
