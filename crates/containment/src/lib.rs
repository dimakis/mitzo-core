//! Per-session process containment for the Mitzo kernel.
//!
//! Placeholder: the containment work replaces this crate's contents. It exists
//! so the workspace layout and CI are in place before that code lands.

/// Name of this crate, used by the workspace smoke test.
pub const CRATE: &str = env!("CARGO_PKG_NAME");

#[cfg(test)]
mod tests {
    #[test]
    fn crate_name_is_stable() {
        assert_eq!(super::CRATE, "mitzo-containment");
    }
}
