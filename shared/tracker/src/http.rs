//! Asking a tracker's server, through the system's `curl` like updates do. The token goes to
//! curl through its input: what is on a command line, every program on the computer can read.

use std::io::Write as _;
use std::process::Stdio;

use hefest_sys::process::background_command;
use serde_json::Value;

/// The most that is read of an answer.
const MOST: &str = "20000000";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
}

impl Method {
    fn name(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
        }
    }
}

/// A server and how to tell it who asks.
#[derive(Clone)]
pub struct Server {
    /// Without a slash at the end.
    base: String,
    /// The value of the header with the token.
    auth: Option<(&'static str, String)>,
    headers: Vec<String>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the token.
        f.debug_struct("Server").field("base", &self.base).finish()
    }
}

impl Server {
    pub fn new(base: &str, auth: Option<(&'static str, String)>, headers: &[&str]) -> Server {
        Server {
            base: base.trim_end_matches('/').into(),
            auth,
            headers: headers.iter().map(|h| h.to_string()).collect(),
        }
    }

    pub fn get(&self, path: &str) -> Result<Value, String> {
        self.ask(Method::Get, path, None, "application/json")
    }

    pub fn send(&self, method: Method, path: &str, body: &Value) -> Result<Value, String> {
        self.ask(method, path, Some(body), "application/json")
    }

    /// Blocking: call it off the UI thread.
    pub fn ask(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        content: &str,
    ) -> Result<Value, String> {
        let mut config = String::new();
        let mut line = |key: &str, value: &str| {
            config.push_str(&format!("{key} = \"{}\"\n", quoted(value)));
        };
        line("url", &format!("{}{path}", self.base));
        line("request", method.name());
        line("header", "Accept: application/json");
        for h in &self.headers {
            line("header", h);
        }
        if let Some((name, value)) = &self.auth {
            // One that has a line break in it would add a header of its own.
            if value.chars().any(char::is_control) {
                return Err("The token has a line break in it: paste it again".into());
            }
            line("header", &format!("{name}: {value}"));
        }
        // Deleted when dropped, and only this user can read it.
        let mut sent = None;
        if let Some(body) = body {
            let mut file = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
            let bytes = body.to_string();
            file.write_all(bytes.as_bytes())
                .map_err(|e| e.to_string())?;
            line("header", &format!("Content-Type: {content}"));
            line("data-binary", &format!("@{}", file.path().display()));
            sent = Some(file);
        }
        let mut curl = background_command("curl")
            // Redirects are not followed, whatever the user's .curlrc says: the token is for
            // this server alone.
            .args([
                "--no-location",
                "-sS",
                "--proto",
                "=https,http",
                "--globoff",
            ])
            .args(["--connect-timeout", "10", "--max-time", "40"])
            .args(["--max-filesize", MOST, "-A", "hefest"])
            .args(["-w", "\n%{http_code}", "--config", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Cannot run curl: {e}"))?;
        if let Some(mut input) = curl.stdin.take() {
            input
                .write_all(config.as_bytes())
                .map_err(|e| e.to_string())?;
        }
        let out = curl.wait_with_output().map_err(|e| e.to_string())?;
        drop(sent);
        if !out.status.success() {
            let said = String::from_utf8_lossy(&out.stderr);
            let said = said.trim();
            let said = said.split_once(") ").map_or(said, |(_, s)| s);
            return Err(unreachable(self.host(), out.status.code(), said));
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let (text, code) = text.rsplit_once('\n').unwrap_or(("", &text));
        self.answer(text, code.trim())
    }

    fn host(&self) -> &str {
        let rest = self.base.split_once("://").map_or("", |(_, r)| r);
        rest.split('/').next().unwrap_or_default()
    }

    fn answer(&self, text: &str, code: &str) -> Result<Value, String> {
        let host = self.host();
        let value: Option<Value> = serde_json::from_str(text).ok();
        let why = || value.as_ref().and_then(reason).unwrap_or_default();
        let because = |said: &str| match why() {
            why if why.is_empty() => format!("{host}: {said}"),
            why => format!("{host}: {said} ({why})"),
        };
        match code {
            "200" | "201" | "204" => match value {
                Some(v) => Ok(v),
                None if text.trim().is_empty() => Ok(Value::Null),
                // Azure DevOps answers with a page to sign in.
                None => Err(format!("{host} did not accept the token")),
            },
            // The same, when it does so elsewhere.
            "203" | "301" | "302" | "303" | "307" | "308" => {
                Err(format!("{host} sends us elsewhere: is the token right?"))
            }
            "401" => Err(because("the token is not accepted")),
            "403" => Err(because("the token does not allow this")),
            "404" => Err(because("not found, or the token does not show it")),
            "429" => Err(because("too many questions, try again in a while")),
            _ => Err(because(&format!("error {code}"))),
        }
    }
}

/// Why a server did not answer, in words that say what to do about it.
fn unreachable(host: &str, code: Option<i32>, said: &str) -> String {
    match code {
        Some(6) => format!("{host} was not found. Is the address right, and are you online?"),
        Some(7) => format!("{host} does not answer. Is the server running, and are you online?"),
        Some(28) => format!("{host} took too long to answer. Try again in a while."),
        _ => format!("{host}: {said}"),
    }
}

/// A value in a config file of curl.
fn quoted(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

/// What went wrong, in the words of the server. Each has a place of its own for them.
fn reason(v: &Value) -> Option<String> {
    let mut found = Vec::new();
    let mut take = |v: &Value| {
        if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
            found.push(s.to_string());
        }
    };
    for key in ["message", "error", "error_description"] {
        take(&v[key]);
    }
    for all in [&v["errorMessages"], &v["errors"]] {
        for e in all.as_array().into_iter().flatten() {
            take(e);
            take(&e["message"]);
        }
    }
    for (field, said) in v["errors"].as_object().into_iter().flatten() {
        if let Some(said) = said.as_str() {
            found.push(format!("{field}: {said}"));
        }
    }
    let text = hefest_core::model::ticket::one_line(&found.join("; "));
    let short: String = text.chars().take(300).collect();
    (!short.is_empty()).then_some(short)
}

pub use hefest_sys::encoded;

pub fn base64(bytes: &[u8]) -> String {
    const ALL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for part in bytes.chunks(3) {
        let at = |i: usize| u32::from(part.get(i).copied().unwrap_or(0));
        let n = at(0) << 16 | at(1) << 8 | at(2);
        for i in 0..4 {
            if i <= part.len() {
                out.push(char::from(ALL[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_token_does_not_follow_a_redirect() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;
        let (near, far) = (
            TcpListener::bind("127.0.0.1:0").unwrap(),
            TcpListener::bind("127.0.0.1:0").unwrap(),
        );
        let base = format!("http://{}", near.local_addr().unwrap());
        let to = format!("http://{}/", far.local_addr().unwrap());
        let served = std::thread::spawn(move || {
            let (mut s, _) = near.accept().unwrap();
            let mut asked = [0; 4096];
            let n = s.read(&mut asked).unwrap();
            let head = "HTTP/1.1 302 Found\r\nContent-Length: 0\r\nConnection: close";
            write!(s, "{head}\r\nLocation: {to}\r\n\r\n").unwrap();
            String::from_utf8_lossy(&asked[..n]).to_string()
        });
        let server = Server::new(&base, Some(("PRIVATE-TOKEN", "secret".into())), &[]);
        let said = server.get("/x").unwrap_err();
        assert!(said.contains("elsewhere"), "{said}");
        assert!(served.join().unwrap().contains("PRIVATE-TOKEN: secret"));
        far.set_nonblocking(true).unwrap();
        assert!(far.accept().is_err());
    }

    #[test]
    fn letters_for_a_header_and_a_path() {
        for (text, code) in [
            ("", ""),
            ("a", "YQ=="),
            ("ab", "YWI="),
            (":tök", "OnTDtms="),
        ] {
            assert_eq!(base64(text.as_bytes()), code);
        }
        assert_eq!(encoded("a b/ü"), "a%20b%2F%C3%BC");
        assert_eq!(quoted("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
    }

    #[test]
    fn servers_say_what_went_wrong_in_their_own_ways() {
        let s = Server::new("https://a.example/x/", None, &[]);
        let said = |text: &str, code: &str| s.answer(text, code).unwrap_err();
        assert_eq!(
            said(
                r#"{"errorMessages":["No such project"],"errors":{"summary":"needed"}}"#,
                "400"
            ),
            "a.example: error 400 (No such project; summary: needed)"
        );
        assert_eq!(
            said(r#"{"message":"Bad credentials"}"#, "401"),
            "a.example: the token is not accepted (Bad credentials)"
        );
        assert_eq!(
            said("<html>Sign in", "200"),
            "a.example did not accept the token"
        );
        assert_eq!(s.answer("", "204"), Ok(Value::Null));
    }
}
