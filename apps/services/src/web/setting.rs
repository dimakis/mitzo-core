//! How free web access is: the owner's setting, in a small file of its own
//! that is read at every call, so that a change holds from the next one on.
//!
//! ```json
//! {"pages": {"only": ["docs.rs", "rust-lang.org"]}, "never": ["example.com"],
//!  "search": "tavily"}
//! ```
//!
//! - `pages` is `"any"` (every public page), `"none"`, or `{"only": [...]}`:
//!   pages on these sites and on the names under them.
//! - `never` lists sites that are not read whatever `pages` says. It may be
//!   left out.
//! - `search` is the one source that searches are sent to, `"brave"` or
//!   `"tavily"`, or `"none"` for no searches. Left out, it is `"brave"`. What
//!   `pages` and `never` say does not change what a search finds, only what
//!   can then be read.
//!
//! Without a file configured, every public page may be read, and searches go to
//! Brave. A file that is
//! configured and cannot be read, or does not fit, allows nothing: a mistake
//! in it never makes access freer than the owner asked for.

use std::io::Read;
use std::path::Path;

use serde::Deserialize;
use url::Url;

use super::address::{is_under, site};
use super::search::Source;

/// The most bytes the file may have.
const FILE_MAX: u64 = 64 << 10;

/// Which pages may be read.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Pages {
    /// Every public page.
    Any,
    /// No page.
    None,
    /// Pages on these sites, and on the names under them.
    Only(Vec<String>),
}

/// Where searches go.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Search {
    #[default]
    Brave,
    Tavily,
    /// Nowhere.
    None,
}

/// The owner's setting.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Setting {
    pages: Pages,
    #[serde(default)]
    never: Vec<String>,
    #[serde(default)]
    search: Search,
}

impl Setting {
    /// What holds without a file.
    fn free() -> Self {
        Setting {
            pages: Pages::Any,
            never: Vec::new(),
            search: Search::default(),
        }
    }

    /// Reads the file at `path`, if one is configured. The error is for the
    /// operator.
    pub(super) fn read(path: Option<&Path>) -> Result<Self, String> {
        let Some(path) = path else {
            return Ok(Self::free());
        };
        let mut text = String::new();
        let read = std::fs::File::open(path)
            .and_then(|f| f.take(FILE_MAX + 1).read_to_string(&mut text))
            .map_err(|e| e.to_string());
        read.and_then(|_| match text.len() as u64 {
            0..=FILE_MAX => Self::parse(&text),
            _ => Err(format!("over {FILE_MAX} bytes")),
        })
        .map_err(|why| format!("{}: {why}", path.display()))
    }

    fn parse(text: &str) -> Result<Self, String> {
        let mut setting: Setting = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let only = match &mut setting.pages {
            Pages::Only(sites) => sites.as_mut_slice(),
            Pages::Any | Pages::None => &mut [],
        };
        for name in only.iter_mut().chain(&mut setting.never) {
            *name =
                site(name).ok_or_else(|| format!("{name:?} is no site's name, such as docs.rs"))?;
        }
        Ok(setting)
    }

    /// Whether the page at `url` may be read. The error is told to the agent.
    pub(super) fn allows(&self, url: &Url) -> Result<(), String> {
        let host = url.host_str().unwrap_or("");
        let on = |sites: &[String]| sites.iter().any(|site| is_under(host, site));
        match &self.pages {
            Pages::None => Err("The owner has turned reading web pages off.".into()),
            Pages::Only(sites) if !on(sites) => Err(format!(
                "{host} is not among the sites that the owner allows."
            )),
            _ if on(&self.never) => Err(format!("The owner does not allow {host}.")),
            _ => Ok(()),
        }
    }

    /// The one source that a search may be sent to. The error is told to the
    /// agent.
    pub(super) fn source(&self) -> Result<Source, String> {
        match self.search {
            Search::Brave => Ok(Source::Brave),
            Search::Tavily => Ok(Source::Tavily),
            Search::None => Err("The owner has turned web searches off.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allows(setting: &str, url: &str) -> bool {
        let setting = Setting::parse(setting).expect(setting);
        setting.allows(&Url::parse(url).expect(url)).is_ok()
    }

    #[test]
    fn each_choice_allows_what_it_says() {
        let any = r#"{"pages": "any", "never": ["Example.com"]}"#;
        assert!(allows(any, "https://docs.rs/a"));
        assert!(!allows(any, "https://example.com/a"));
        assert!(!allows(any, "https://www.example.com/a"));
        assert!(allows(any, "https://notexample.com/a"));

        let only = r#"{"pages": {"only": ["rust-lang.org"]}, "never": ["play.rust-lang.org"]}"#;
        assert!(allows(only, "https://doc.rust-lang.org/a"));
        assert!(!allows(only, "https://docs.rs/"));
        assert!(!allows(only, "https://play.rust-lang.org/"));

        assert!(!allows(r#"{"pages": "none"}"#, "https://docs.rs/"));
        assert!(!allows(r#"{"pages": {"only": []}}"#, "https://docs.rs/"));
    }

    /// Brave unless the file says otherwise, also in one from before there
    /// were searches.
    #[test]
    fn searches_go_to_the_one_source_that_is_named() {
        let source = |setting: &str| Setting::parse(setting).expect(setting).source();
        assert_eq!(Setting::free().source(), Ok(Source::Brave));
        assert_eq!(source(r#"{"pages": "none"}"#), Ok(Source::Brave));
        let named = |name: &str| source(&format!(r#"{{"pages": "any", "search": "{name}"}}"#));
        assert_eq!(named("brave"), Ok(Source::Brave));
        assert_eq!(named("tavily"), Ok(Source::Tavily));
        assert!(named("none").is_err_and(|why| why.contains("turned web searches off")));
    }

    #[test]
    fn a_setting_that_does_not_fit_is_an_error() {
        for bad in [
            "",
            "{}",
            r#"{"pages": "all"}"#,
            r#"{"pages": "any", "nevr": ["a.com"]}"#,
            r#"{"pages": "any", "search": "google"}"#,
            r#"{"pages": "any", "search": ["brave", "tavily"]}"#,
            r#"{"pages": {"only": ["*.rs"]}}"#,
            r#"{"pages": "any", "never": ["https://a.com/b"]}"#,
        ] {
            Setting::parse(bad).expect_err(bad);
        }
    }

    #[test]
    fn a_file_that_is_named_has_to_be_there() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("web.json");
        assert_eq!(Setting::read(None), Ok(Setting::free()));
        Setting::read(Some(&path)).expect_err("no file");
        std::fs::write(&path, r#"{"pages": "none"}"#).expect("written");
        let read = Setting::read(Some(&path)).expect("read");
        assert_eq!(read.pages, Pages::None);
        let long = usize::try_from(FILE_MAX).expect("fits") + 1;
        std::fs::write(&path, " ".repeat(long)).expect("written");
        let why = Setting::read(Some(&path)).expect_err("too long");
        assert!(why.contains("over"), "{why}");
    }
}
