//! The built client (`apps/client/dist`), served from the gateway's own
//! origin so that the login cookie and the event stream are same-origin.
//!
//! Every file is read into memory once, at start-up: a request can name only
//! a file that was there, so no request path reaches the file system. A path
//! that is not a file and has no extension is a client route and gets
//! `index.html`.

use std::collections::HashMap;
use std::path::Path;

use axum::body::Body;
use axum::http::{HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

/// The page's security policy: only this origin's scripts, styles and
/// connections; no framing.
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self'; \
    style-src 'self'; img-src 'self' data:; connect-src 'self'; font-src 'self'; \
    object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// The largest client the gateway loads, in bytes.
const MAX_TOTAL: u64 = 64 << 20;

struct File {
    body: Vec<u8>,
    content_type: &'static str,
}

/// The client's files, by URL path.
pub struct ClientFiles {
    files: HashMap<String, File>,
}

impl std::fmt::Debug for ClientFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientFiles")
            .field("files", &self.files.len())
            .finish()
    }
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, ext)| ext) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("webmanifest") => "application/manifest+json",
        Some("woff2") => "font/woff2",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

impl ClientFiles {
    /// Reads every file under `dir`. Fails if it has no `index.html`.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let mut files = HashMap::new();
        let mut total = 0u64;
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            let entries = std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))?;
            for entry in entries {
                let entry = entry.map_err(|e| format!("{}: {e}", d.display()))?;
                let kind = entry
                    .file_type()
                    .map_err(|e| format!("{}: {e}", entry.path().display()))?;
                let path = entry.path();
                if kind.is_dir() {
                    stack.push(path);
                    continue;
                }
                if !kind.is_file() {
                    // Symbolic links and the like are not served.
                    continue;
                }
                let rel = path
                    .strip_prefix(dir)
                    .map_err(|e| e.to_string())?
                    .to_str()
                    .ok_or_else(|| format!("{}: not UTF-8", path.display()))?
                    .replace('\\', "/");
                let body = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                total += body.len() as u64;
                if total > MAX_TOTAL {
                    return Err(format!(
                        "{} is larger than {MAX_TOTAL} bytes",
                        dir.display()
                    ));
                }
                let url = format!("/{rel}");
                let content_type = content_type(&url);
                files.insert(url, File { body, content_type });
            }
        }
        if !files.contains_key("/index.html") {
            return Err(format!("{} has no index.html", dir.display()));
        }
        Ok(Self { files })
    }

    /// The answer for a `GET` or `HEAD` of `uri`.
    pub fn serve(&self, method: &Method, uri: &Uri) -> Response {
        if method != Method::GET && method != Method::HEAD {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        let path = uri.path();
        if path.starts_with("/api/") {
            return StatusCode::NOT_FOUND.into_response();
        }
        // A loaded file is served as itself. A missing built asset is 404,
        // never the page in its place. Anything else is a client route
        // (whatever its last segment looks like) and gets the page.
        let (key, file) = match self.files.get_key_value(path) {
            Some((k, f)) => (k.as_str(), f),
            None if path.starts_with("/assets/") => {
                return StatusCode::NOT_FOUND.into_response();
            }
            None => ("/index.html", &self.files["/index.html"]),
        };
        let mut r = if method == Method::HEAD {
            Response::new(Body::empty())
        } else {
            Response::new(Body::from(file.body.clone()))
        };
        let h = r.headers_mut();
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static(file.content_type),
        );
        // Vite names built assets by content hash; everything else may change.
        let cache = if key.starts_with("/assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
        r
    }
}

/// Security headers for every response.
pub fn security_headers(r: &mut Response) {
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CONTENT_SECURITY_POLICY),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("index.html"), "<html>app</html>").unwrap();
        std::fs::create_dir(d.path().join("assets")).unwrap();
        std::fs::write(d.path().join("assets/app-1a2b.js"), "js").unwrap();
        std::fs::write(d.path().join("favicon.svg"), "<svg/>").unwrap();
        d
    }

    async fn get(files: &ClientFiles, path: &str) -> (StatusCode, String, String) {
        use http_body_util::BodyExt;
        let r = files.serve(&Method::GET, &path.parse().unwrap());
        let status = r.status();
        let ct = r
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap().to_owned())
            .unwrap_or_default();
        let body = r.into_body().collect().await.unwrap().to_bytes();
        (status, ct, String::from_utf8_lossy(&body).into_owned())
    }

    #[tokio::test]
    async fn files_routes_and_nothing_else() {
        let d = dir();
        let files = ClientFiles::load(d.path()).unwrap();
        assert_eq!(
            get(&files, "/assets/app-1a2b.js").await,
            (
                StatusCode::OK,
                "text/javascript; charset=utf-8".into(),
                "js".into()
            )
        );
        // The page itself, and any client route (a dot in its last segment
        // included), get the page. A path that climbs out of the directory
        // names no file: at most it is a client route, never a file read.
        for route in [
            "/",
            "/index.html",
            "/sign-in",
            "/chat/7",
            "/chat/v1.2",
            "/../Cargo.toml",
        ] {
            let (s, ct, body) = get(&files, route).await;
            assert_eq!(
                (s, body.as_str()),
                (StatusCode::OK, "<html>app</html>"),
                "{route}"
            );
            assert!(ct.starts_with("text/html"));
        }
        // A missing built asset, and the API, are never the page.
        for missing in ["/assets/missing.js", "/assets/../../x.js", "/api/nope"] {
            assert_eq!(
                get(&files, missing).await.0,
                StatusCode::NOT_FOUND,
                "{missing}"
            );
        }
    }

    #[test]
    fn a_directory_without_index_html_is_refused() {
        let d = tempfile::tempdir().unwrap();
        assert!(ClientFiles::load(d.path()).is_err());
    }
}
