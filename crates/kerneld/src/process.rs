//! What the kernel's process does to itself before it holds a credential.

use std::io;

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

/// Makes sure that this process, and every one it starts, never writes a
/// core dump: its memory can hold a credential (section 4.3, `ENROL-key`).
/// Without root's rights, neither can raise the limit again.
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
    fn both_limits_are_zero_and_setting_them_again_is_no_error() {
        for _ in 0..2 {
            no_core_dumps().unwrap();
            let limit = getrlimit(Resource::Core);
            assert_eq!((limit.current, limit.maximum), (Some(0), Some(0)));
        }
    }
}
