//! What a configuration sets up, and whether what it names can be used: for
//! the operator, before a process is started with it.
//!
//! The process itself starts without a publication, without a document that new
//! chats are to start with, and with a setting that does not fit, and says so
//! when it matters ([`crate::knowledge`], [`crate::web`]). That is right for
//! one that runs for months, and too late for somebody who is installing it.
//! So the installer asks here first.
//!
//! It reads files and nothing else. It does not connect to the store, the
//! kernel, the gateway or the work-item service, which may not run yet.

use std::sync::Arc;
use std::time::Duration;

use crate::config::Config;
use crate::knowledge::part::MAX_BYTES;
use crate::knowledge::{Library, Source};
use crate::{gws, tools, web};

/// What `config` sets up, a line for each thing, or the first thing that
/// cannot be used.
pub fn report(config: &Config) -> Result<String, String> {
    let names: Vec<_> = tools::offered(config).map(|t| t.name).collect();
    let mut lines = vec![match names.as_slice() {
        [] => "tools: none".into(),
        names => format!("tools: {}", names.join(" ")),
    }];
    // Two things read the knowledge: an agent's tool, which needs the provider,
    // and the text that new chats start with, which does not.
    let read = |s: &&Source| config.provider.is_some() || !s.start_with.is_empty();
    if let Some(source) = config.knowledge.as_ref().filter(read) {
        // The failure is in the answer, so it is not reported a second time.
        // The patience is for an agent's read, which this is not.
        let library = Library::new(Some(source.clone()), Arc::new(|_| {}), Duration::ZERO);
        let latest = library.latest().map_err(|e| format!("knowledge: {e}"))?;
        lines.push(format!(
            "knowledge: {} documents, revision {}",
            latest.documents.len(),
            latest.revision
        ));
        if !source.start_with.is_empty() {
            let part = library
                .part()
                .map_err(|e| format!("knowledge: {e} ({})", e.code()))?;
            lines.push(format!(
                "new chats start with: {} of them, {} bytes of at most {MAX_BYTES}",
                source.start_with.len(),
                part.text.len()
            ));
        }
    }
    // Nothing reads the web without the provider.
    if let Some(web) = config.provider.as_ref().and_then(|p| p.web.as_ref()) {
        lines.push(match &web.setting {
            None => "web: no setting file, so every public page may be read".into(),
            Some(path) => {
                web::check_setting(path).map_err(|e| format!("web: {e}"))?;
                "web: the owner's setting can be read".into()
            }
        });
        // Without a key file `web_search` is not offered.
        if web.search.any() {
            let searches = web::check_search(web.setting.as_deref(), &web.search);
            lines.push(format!(
                "search: {}",
                searches.map_err(|e| format!("search: {e}"))?
            ));
        }
    }
    // Nor does anything run `gws` without it.
    if let Some(google) = config.provider.as_ref().and_then(|p| p.gws.as_ref()) {
        gws::check_program(&google.program).map_err(|e| format!("gws: {e}"))?;
        lines.push("gws: the program is there, and its sign-in is not looked at".into());
    }
    Ok(lines.join("\n"))
}
