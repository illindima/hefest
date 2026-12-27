//! Hefest's own server. A build knows its address and keys from `HEFEST_SERVER` and
//! `HEFEST_SERVER_KEYS` at the time it is made; one without them uses GitHub.
//!
//! What a release consists of is signed (Ed25519), with a key the server does not have. So
//! whoever gets hold of the server can hold back a new version, but not hand out one of theirs.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::Stdio;

use anyhow::{Context as _, bail};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ed25519_dalek::{Signature, VerifyingKey};
use hefest_sys::process::background_command;
use serde::Deserialize;

use crate::verify;

/// No release has a file as large.
const LARGEST: u64 = 500_000_000;

#[derive(Debug, Clone)]
pub struct Server {
    base: String,
    keys: Vec<VerifyingKey>,
}

/// A file of a release.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct File {
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Release {
    pub version: String,
    pub files: BTreeMap<String, File>,
}

/// As the server sends it: the text that was signed, and by it the release.
#[derive(Deserialize)]
struct Signed {
    release: String,
    signature: String,
}

/// The server of this build. Development builds can be pointed at another.
pub fn ours() -> Option<Server> {
    let test = |name| {
        let on = cfg!(debug_assertions);
        on.then(|| std::env::var(name).ok()).flatten()
    };
    let base = test("HEFEST_SERVER").or(option_env!("HEFEST_SERVER").map(str::to_string))?;
    let keys = test("HEFEST_SERVER_KEYS").or(option_env!("HEFEST_SERVER_KEYS").map(str::to_string));
    Server::new(&base, &keys.unwrap_or_default())
}

/// A version that knows a server but none of its keys would refuse every update: it is not built.
const _: () = {
    let named = matches!(option_env!("HEFEST_SERVER"), Some(at) if !at.is_empty());
    let keys = matches!(option_env!("HEFEST_SERVER_KEYS"), Some(keys) if !keys.is_empty());
    assert!(
        !named || keys,
        "HEFEST_SERVER is set without HEFEST_SERVER_KEYS"
    );
};

/// Where the user puts a licence, once downloads need one.
fn licence_file() -> Option<PathBuf> {
    let paths = hefest_sys::Paths::detect().ok()?;
    Some(paths.config_dir.join("licence"))
}

impl Server {
    /// `keys`: public keys, in base64url. Several, so that one can be lost.
    fn new(base: &str, keys: &str) -> Option<Self> {
        let base = base.trim().trim_end_matches('/');
        let key = |k: &str| {
            let bytes = URL_SAFE_NO_PAD.decode(k).ok()?;
            VerifyingKey::from_bytes(&bytes.try_into().ok()?).ok()
        };
        let apart = |c: char| c == ',' || c.is_whitespace();
        (!base.is_empty()).then(|| Self {
            base: base.to_string(),
            keys: keys.split(apart).filter_map(key).collect(),
        })
    }

    pub fn address(&self, path: &str) -> String {
        format!("{}/{path}", self.base)
    }

    /// A `curl` that asks this server and follows it nowhere else.
    pub(crate) fn curl(&self) -> std::process::Command {
        let mut cmd = background_command("curl");
        cmd.args(["-fsS", "--retry", "2", "--connect-timeout", "10"]);
        if self.base.starts_with("https:") {
            cmd.args(["--proto", "=https"]);
        }
        cmd
    }

    fn get(&self, path: &str, most: u64, licence: Option<&str>) -> anyhow::Result<Vec<u8>> {
        let url = self.address(path);
        let mut cmd = self.curl();
        cmd.args(["--max-filesize", &most.to_string()]);
        if licence.is_some() {
            // By way of its input: others on this computer can see how a program was started.
            cmd.args(["-H", "@-"]).stdin(Stdio::piped());
        }
        let mut child = cmd
            .arg(&url)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("running curl (is it installed?)")?;
        if let (Some(licence), Some(mut input)) = (licence, child.stdin.take()) {
            writeln!(input, "Authorization: Bearer {licence}")?;
        }
        let out = child.wait_with_output()?;
        if out.status.success() && out.stdout.len() as u64 <= most {
            return Ok(out.stdout);
        }
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let file = licence_file().map(|f| f.display().to_string());
        let file = file.unwrap_or_else(|| "the file licence beside config.yaml".into());
        if said.contains("error: 402") {
            bail!("this version needs a licence. Put yours into {file}");
        }
        if said.contains("error: 403") {
            bail!("the licence in {file} does not cover this version");
        }
        bail!("asking for {url} failed: {said}")
    }

    /// The release in `text`, if one of the keys signed it.
    fn read(&self, text: &[u8]) -> anyhow::Result<Release> {
        let signed: Signed = serde_json::from_slice(text).context("reading the release")?;
        let signature = URL_SAFE_NO_PAD.decode(&signed.signature).ok();
        let signature = signature.and_then(|s| Signature::from_slice(&s).ok());
        let good = signature.is_some_and(|s| {
            let said = signed.release.as_bytes();
            self.keys.iter().any(|k| k.verify_strict(said, &s).is_ok())
        });
        if !good {
            bail!("the release is not signed by Hefest");
        }
        serde_json::from_str(&signed.release).context("reading the release")
    }

    pub fn newest(&self) -> anyhow::Result<Release> {
        self.read(&self.get("latest.json", 1_000_000, None)?)
    }

    pub fn release(&self, version: &str) -> anyhow::Result<Release> {
        let path = format!("download/v{version}/release.json");
        let release = self.read(&self.get(&path, 1_000_000, None)?)?;
        // Signed, but another one: an old version with a known hole, say.
        if release.version != version {
            bail!("the server has {} for {version}", release.version);
        }
        Ok(release)
    }

    /// A file of a release, as it was signed.
    pub fn file(&self, version: &str, name: &str) -> anyhow::Result<Vec<u8>> {
        let mut release = self.release(version)?;
        let about = release.files.remove(name);
        let about = about.with_context(|| format!("{version} has no {name}"))?;
        if about.size > LARGEST {
            bail!("{name} is too large");
        }
        let licence = licence_file().and_then(|f| std::fs::read_to_string(f).ok());
        // One line: more would be headers of their own.
        let licence = licence.as_deref().and_then(|l| l.lines().next());
        let licence = licence.map(str::trim).filter(|l| !l.is_empty());
        let bytes = self.get(&format!("download/v{version}/{name}"), about.size, licence)?;
        verify(&bytes, &about.sha256)?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use ed25519_dalek::{Signer as _, SigningKey};

    fn signed(release: &str, key: &SigningKey) -> Vec<u8> {
        let signature = URL_SAFE_NO_PAD.encode(key.sign(release.as_bytes()).to_bytes());
        let all = serde_json::json!({ "release": release, "signature": signature });
        serde_json::to_vec(&all).unwrap()
    }

    #[test]
    fn only_what_one_of_our_keys_signed_is_a_release() {
        let [first, second, other] = [1, 2, 3].map(|n| SigningKey::from_bytes(&[n; 32]));
        let public = |k: &SigningKey| URL_SAFE_NO_PAD.encode(k.verifying_key().to_bytes());
        let keys = format!("{}, {} junk", public(&first), public(&second));
        let server = Server::new("https://dl.test/", &keys).unwrap();
        assert_eq!(server.address("latest.json"), "https://dl.test/latest.json");
        let text =
            r#"{"version":"0.11.0","at":"2026-12-25","files":{"a":{"size":1,"sha256":"x"}}}"#;
        for key in [&first, &second] {
            let release = server.read(&signed(text, key)).unwrap();
            assert_eq!(release.version, "0.11.0");
            assert_eq!(release.files["a"].size, 1);
        }
        assert!(server.read(&signed(text, &other)).is_err());
        let changed = String::from_utf8(signed(text, &first)).unwrap();
        let changed = changed.replace("0.11.0", "0.12.0");
        assert!(server.read(changed.as_bytes()).is_err());
        // Without a key nothing is good.
        let none = Server::new("https://dl.test", "").unwrap();
        assert!(none.read(&signed(text, &first)).is_err());
        assert!(Server::new(" ", &keys).is_none());
    }
}
