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
use crate::{gws, tools, web};

/// What `config` sets up, a line for each thing, or the first thing that
/// cannot be used.
pub fn report(config: &Config) -> Result<String, String> {
    let names: Vec<_> = tools::offered(config).map(|t| t.name).collect();
    let mut lines = vec![match names.as_slice() {
        [] => "tools: none".into(),
        names => format!("tools: {}", names.join(" ")),
    }];
    // Without the provider nothing here reads the knowledge or the web.
    let Some(provider) = &config.provider else {
        return Ok(lines.join("\n"));
    };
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
    if let Some(web) = &provider.web {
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
    if let Some(google) = &provider.gws {
        gws::check_program(&google.program).map_err(|e| format!("gws: {e}"))?;
        lines.push("gws: the program is there, and its sign-in is not looked at".into());
    }
    Ok(lines.join("\n"))
}
