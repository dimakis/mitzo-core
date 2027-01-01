//! What a configuration sets up, and whether what it names can be used: for
//! the operator, before a process is started with it.
//!
//! The process itself starts without a publication, and with a setting that
//! does not fit, and says so at each call ([`crate::knowledge`],
//! [`crate::web`]). That is right for one that runs for months, and too late
//! for somebody who is installing it. So the installer asks here first.
//!
//! It reads files and nothing else. It does not connect to the store, the
//! kernel, the gateway or the work-item service, which may not run yet.

use std::sync::Arc;
use std::time::Duration;

use crate::config::Config;
use crate::knowledge::Library;
use crate::{tools, web};

/// What `config` sets up, a line for each thing, or the first thing that
/// cannot be used.
pub fn report(config: &Config) -> Result<String, String> {
    let names: Vec<_> = tools::offered(config).map(|t| t.name).collect();
    let mut lines = vec![match names.as_slice() {
        [] => "tools: none".into(),
        names => format!("tools: {}", names.join(" ")),
    }];
    if let Some(source) = &config.knowledge {
        // The failure is in the answer, so it is not reported a second time.
        // The patience is for an agent's read, which this is not.
        let library = Library::new(Some(source.clone()), Arc::new(|_| {}), Duration::ZERO);
        let latest = library.latest().map_err(|e| format!("knowledge: {e}"))?;
        lines.push(format!(
            "knowledge: {} documents, revision {}",
            latest.documents.len(),
            latest.revision
        ));
    }
    if let Some(web) = config.provider.as_ref().and_then(|p| p.web.as_ref()) {
        web::check_setting(web.setting.as_deref()).map_err(|e| format!("web: {e}"))?;
        lines.push("web: the owner's setting can be read".into());
    }
    Ok(lines.join("\n"))
}
