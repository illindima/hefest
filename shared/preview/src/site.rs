//! What a web page gets when it is previewed: itself, with what is typed and not saved yet, and
//! the files of its folder.
//!
//! The page may be anyone's. It gets nothing from outside the folder that is open, nothing whose
//! name begins with a dot (`.env`, `.git`), and, unless the folder is trusted, it runs no scripts
//! and loads nothing from the web.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use crate::MOST_BYTES;
use crate::markdown::decoded;

/// What a page of a folder that is not trusted may do: look like itself.
const TAME: &str = "default-src 'none'; img-src 'self' data: blob:; media-src 'self' data: blob:; \
    style-src 'self' 'unsafe-inline'; font-src 'self' data:; frame-src 'self'; script-src 'none'; \
    connect-src 'none'; object-src 'none'; form-action 'none'; base-uri 'self'";

/// The answer to a page that asks for a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub found: bool,
    pub kind: &'static str,
    /// Its `Content-Security-Policy`.
    pub policy: Option<&'static str>,
    pub body: Vec<u8>,
}

/// A page and the folder it may use.
#[derive(Debug)]
pub struct Site {
    page: PathBuf,
    root: PathBuf,
    /// `root` without links, which nothing may lead out of.
    real: PathBuf,
    free: bool,
    /// What is in an editor and not in the file.
    text: Mutex<Option<String>>,
    used: Mutex<HashSet<PathBuf>>,
}

impl Site {
    /// `free`: the folder is trusted, so the page may do what it does in a browser.
    pub fn new(page: &Path, root: &Path, free: bool) -> Self {
        Self {
            page: page.to_path_buf(),
            root: root.to_path_buf(),
            real: root.canonicalize().unwrap_or_else(|_| root.to_path_buf()),
            free,
            text: Mutex::default(),
            used: Mutex::default(),
        }
    }

    pub fn is_free(&self) -> bool {
        self.free
    }

    /// Where the page is, for [`Site::answer`].
    pub fn address(&self) -> String {
        let rel = self.page.strip_prefix(&self.root).unwrap_or(&self.page);
        let parts = rel.components().filter_map(|c| match c {
            Component::Normal(name) => name.to_str(),
            _ => None,
        });
        parts.map(|p| format!("/{}", encoded(p))).collect()
    }

    /// What the page is now; `None`: what is in its file.
    pub fn write(&self, text: Option<String>) {
        *self.text.lock().unwrap_or_else(|e| e.into_inner()) = text;
    }

    /// What is typed and not saved yet.
    pub fn written(&self) -> Option<String> {
        self.text.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Whether the page was given this file.
    pub fn uses(&self, path: &Path) -> bool {
        let used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        path == self.page || used.contains(path)
    }

    /// The file at an address of the page, with `%20` and the like, without `?` and `#`.
    pub fn answer(&self, address: &str) -> Answer {
        let got = self.find(address).and_then(|path| {
            let text = match path == self.page {
                true => self.written(),
                false => None,
            };
            let body = match text {
                Some(text) => text.into_bytes(),
                None => hefest_sys::files::read(&path, MOST_BYTES).ok()?,
            };
            Some((path, body))
        });
        let policy = (!self.free).then_some(TAME);
        let Some((path, body)) = got else {
            return Answer {
                found: false,
                kind: "text/plain",
                policy,
                body: b"There is no such file in this folder.".to_vec(),
            };
        };
        let kind = kind(&path, &body);
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        used.insert(path);
        Answer {
            found: true,
            kind,
            policy,
            body,
        }
    }

    fn find(&self, address: &str) -> Option<PathBuf> {
        let address = decoded(address.split(['?', '#']).next()?)?;
        let mut rel = PathBuf::new();
        for part in address.split('/').filter(|p| !p.is_empty()) {
            // A browser has resolved `..` already.
            if part.starts_with('.') || part.contains(['\\', ':', '\0']) {
                return None;
            }
            rel.push(part);
        }
        // `/style.css` is beside a page that is the top of its site, which may be a folder of
        // this one.
        let up = self.page.parent()?.ancestors();
        let up = up.take_while(|f| f.starts_with(&self.root));
        let all = std::iter::once(self.root.as_path()).chain(up);
        all.map(|f| f.join(&rel)).find_map(|path| {
            let path = match path.is_dir() {
                true => path.join("index.html"),
                false => path,
            };
            // The page may be new, and in no file yet.
            let inside = |p: &Path| p.canonicalize().is_ok_and(|p| p.starts_with(&self.real));
            (path == self.page || path.is_file() && inside(&path)).then_some(path)
        })
    }
}

fn encoded(name: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.~".contains(&b);
    let one = |b: u8| match plain(b) {
        true => char::from(b).to_string(),
        false => format!("%{b:02X}"),
    };
    name.bytes().map(one).collect()
}

fn kind(path: &Path, body: &[u8]) -> &'static str {
    let ending = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    match ending.to_ascii_lowercase().as_str() {
        // Without a word about it, a browser takes text for an old kind of it.
        "html" | "htm" if std::str::from_utf8(body).is_ok() => "text/html; charset=utf-8",
        "html" | "htm" => "text/html",
        "xhtml" => "application/xhtml+xml",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "txt" | "md" | "csv" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" | "apng" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn folder(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("hefest-site-{name}-{}", std::process::id()));
        for (file, text) in [
            ("secret.txt", "s"),
            ("shop/.env", "KEY=1"),
            ("shop/logo.svg", "<svg/>"),
            ("shop/web site/index.html", "<p>saved</p>"),
            ("shop/web site/style.css", "p{}"),
            ("shop/web site/docs/index.html", "docs"),
        ] {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Folder(dir)
    }

    #[test]
    fn a_page_gets_itself_and_its_folder() {
        let dir = folder("own");
        let root = dir.0.join("shop");
        let page = root.join("web site/index.html");
        let site = Site::new(&page, &root, true);
        assert_eq!(site.address(), "/web%20site/index.html");
        let of = |a: &str| String::from_utf8(site.answer(a).body).unwrap();
        assert_eq!(of(&site.address()), "<p>saved</p>");
        site.write(Some("<p>typed</p>".into()));
        assert_eq!(of("/web%20site/index.html?x#y"), "<p>typed</p>");
        assert_eq!(of("/web%20site/"), "<p>typed</p>");
        assert_eq!(of("/web%20site/style.css"), "p{}");
        assert_eq!(of("/style.css"), "p{}", "from the top of its site");
        assert_eq!(of("/logo.svg"), "<svg/>");
        assert_eq!(of("/docs"), "docs");
        let css = site.answer("/style.css");
        assert_eq!((css.kind, css.policy), ("text/css; charset=utf-8", None));
        assert!(site.uses(&root.join("web site/style.css")) && site.uses(&page));
        assert!(!site.uses(&root.join("other.css")));
    }

    #[test]
    fn a_page_gets_nothing_else() {
        let dir = folder("else");
        let root = dir.0.join("shop");
        let site = Site::new(&root.join("web site/index.html"), &root, false);
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.0.join("secret.txt"), root.join("link.txt")).unwrap();
        for no in [
            "/.env",
            "/../secret.txt",
            "/%2e%2e/secret.txt",
            "/web%20site/..%2f..%2f..%2fsecret.txt",
            "/link.txt",
            "/C:/secret.txt",
            "/nothing.css",
        ] {
            let got = site.answer(no);
            assert!(!got.found && got.body.starts_with(b"There is no"), "{no}");
        }
        let policy = site.answer(&site.address()).policy.unwrap();
        assert!(policy.contains("script-src 'none'") && policy.contains("connect-src 'none'"));
        assert!(!policy.contains("http"));
    }
}
