//! `trackers.yaml`: the trackers whose tickets are shown, such as Jira or Azure DevOps. It is
//! beside `config.yaml` and the user's own: a project's files cannot name a tracker, because a
//! token is sent to it. The tokens are not in it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::ConfigError;
use crate::model::ticket::Ticket;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Trackers {
    pub trackers: Vec<Connection>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
    Jira,
    Azure,
    Github,
    Gitlab,
    Linear,
}

impl Service {
    pub const ALL: [Service; 5] = [
        Service::Jira,
        Service::Azure,
        Service::Github,
        Service::Gitlab,
        Service::Linear,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Service::Jira => "Jira",
            Service::Azure => "Azure DevOps",
            Service::Github => "GitHub",
            Service::Gitlab => "GitLab",
            Service::Linear => "Linear",
        }
    }

    /// An address to show as an example.
    pub fn example(self) -> &'static str {
        match self {
            Service::Jira => "https://your-team.atlassian.net/browse/SHOP",
            Service::Azure => "https://dev.azure.com/your-team/shop",
            Service::Github => "https://github.com/your-team/shop",
            Service::Gitlab => "https://gitlab.com/your-team/shop",
            Service::Linear => "https://linear.app/your-team/team/SHOP",
        }
    }

    /// What the token has to allow.
    pub fn token(self) -> &'static str {
        match self {
            Service::Jira => "An API token of your Atlassian account, or a personal access token",
            Service::Azure => "A personal access token with Work Items: read & write",
            Service::Github => "A fine-grained token with Issues: read and write",
            Service::Gitlab => "A personal access token with the scope api",
            Service::Linear => "A personal API key",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    /// How it is called on the screen, and its token on this computer.
    pub name: String,
    pub service: Service,
    /// The server, without a path of a project.
    pub url: String,
    /// `SHOP`, `your-team/shop`, or what the service calls a project.
    pub project: String,
    /// The account's address, where the token alone does not say whose it is (Jira Cloud).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub user: String,
    /// More to ask for, in the service's own language (JQL or WIQL).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub query: String,
    /// An environment variable with the token, instead of the one that is kept.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token_env: String,
    /// Shown only in these folders and those below them. Empty: everywhere.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
}

/// Where tickets come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The files of the project in this folder.
    Own(PathBuf),
    Tracker(Arc<Connection>),
}

impl Source {
    pub fn name(&self) -> String {
        match self {
            Source::Own(folder) => {
                let name = folder.file_name().unwrap_or(folder.as_os_str());
                name.to_string_lossy().into_owned()
            }
            Source::Tracker(c) => c.name.clone(),
        }
    }

    /// What it is, beside the name.
    pub fn kind(&self) -> &'static str {
        match self {
            Source::Own(_) => "this project",
            Source::Tracker(c) => c.service.label(),
        }
    }
}

/// A source and what is in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub source: Source,
    /// None: not read yet.
    pub tickets: Option<Result<Vec<Ticket>, String>>,
}

impl Trackers {
    pub const FILE: &str = "trackers.yaml";

    const HEAD: &str = "\
# Trackers whose tasks Hefest shows. \"Tasks: connect a tracker\" adds one.
# Tokens are not kept here. More for each: query (JQL or WIQL), token_env (a variable with
# the token), folders (the only folders to show it in).
";

    pub fn from_yaml(text: &str) -> Result<(Trackers, Vec<String>), ConfigError> {
        super::parse(text, Trackers::FILE)
    }

    pub fn to_yaml(&self) -> Result<String, ConfigError> {
        let yaml = serde_yaml_ng::to_string(self).map_err(|e| ConfigError(e.to_string()))?;
        Ok(format!("{}{yaml}", Trackers::HEAD))
    }

    /// What to show when these folders are open: each folder's own, then the trackers.
    pub fn sources(&self, open: &[PathBuf], home: Option<&Path>) -> Vec<Source> {
        let within = |c: &&Connection| {
            c.folders.is_empty()
                || c.folders.iter().any(|f| {
                    let f = match (f.strip_prefix("~/"), home) {
                        (Some(rest), Some(home)) => home.join(rest),
                        _ => PathBuf::from(f),
                    };
                    open.iter().any(|o| o.starts_with(&f))
                })
        };
        let trackers = self.trackers.iter().filter(within);
        open.iter()
            .cloned()
            .map(Source::Own)
            .chain(trackers.cloned().map(Arc::new).map(Source::Tracker))
            .collect()
    }

    /// Adds one under a name nobody else has. The same project again replaces the old one.
    pub fn add(&mut self, mut new: Connection) -> String {
        let same = |c: &Connection| {
            (c.service, &c.url, &c.project) == (new.service, &new.url, &new.project)
        };
        if let Some(old) = self.trackers.iter_mut().find(|c| same(c)) {
            old.user = new.user;
            return old.name.clone();
        }
        let taken = |name: &str| self.trackers.iter().any(|c| c.name == name);
        let base = new.name.clone();
        let mut n = 2;
        while taken(&new.name) {
            new.name = format!("{base} {n}");
            n += 1;
        }
        let name = new.name.clone();
        self.trackers.push(new);
        name
    }
}

impl Connection {
    /// From the address of a project, a board or a ticket, as copied from the browser.
    pub fn from_address(address: &str) -> Result<Connection, String> {
        let address = address.trim();
        let (scheme, rest) = address
            .split_once("://")
            .ok_or("Paste the whole address, with https://")?;
        let rest = rest.split(['?', '#']).next().unwrap_or(rest);
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host = host.to_lowercase();
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        let at = |i: usize| parts.get(i).copied().unwrap_or_default();
        let after = |word: &str| {
            let found = parts.iter().position(|p| p.eq_ignore_ascii_case(word));
            found.and_then(|i| parts.get(i + 1)).copied()
        };
        let site = format!("{scheme}://{host}");
        let (service, url, project) = if host == "linear.app" {
            let team = after("team").or_else(|| after("issue").map(before_number));
            let team = team.ok_or("Open a team in Linear and copy that address")?;
            let url = "https://api.linear.app".to_string();
            (Service::Linear, url, team.to_uppercase())
        } else if host == "dev.azure.com" {
            let project = Some(at(1)).filter(|p| !p.is_empty() && !p.starts_with('_'));
            let project = project.ok_or("The address has to name the project, too")?;
            (Service::Azure, format!("{site}/{}", at(0)), project.into())
        } else if host.ends_with(".visualstudio.com") {
            // Some have the collection before the project.
            let first = usize::from(at(0).eq_ignore_ascii_case("DefaultCollection"));
            let project = Some(at(first)).filter(|p| !p.is_empty() && !p.starts_with('_'));
            let project = project.ok_or("The address has to name the project, too")?;
            (Service::Azure, site, project.into())
        } else if host.contains("gitlab") {
            let end = parts.iter().position(|p| *p == "-").unwrap_or(parts.len());
            if end < 2 {
                return Err("The address has to name the project, too".into());
            }
            (Service::Gitlab, site, parts[..end].join("/"))
        } else if host == "github.com" || host.contains("github") {
            if at(1).is_empty() {
                return Err("The address has to name the repository, too".into());
            }
            let url = if host == "github.com" {
                "https://api.github.com".into()
            } else {
                format!("{site}/api/v3")
            };
            let repo = at(1).trim_end_matches(".git");
            (Service::Github, url, format!("{}/{repo}", at(0)))
        } else if parts.contains(&"_workitems") || parts.contains(&"_boards") {
            // Azure DevOps Server: a collection, then the project.
            let own = parts.iter().position(|p| p.starts_with('_')).unwrap_or(0);
            if own < 2 {
                return Err("The address has to name the project, too".into());
            }
            let url = format!("{site}/{}", parts[..own - 1].join("/"));
            (Service::Azure, url, parts[own - 1].into())
        } else {
            let key = after("browse").map(before_number);
            let key = key.or_else(|| after("projects"));
            let key = key.ok_or(
                "Open an issue or a project there and copy that address, for example \
                 https://your-team.atlassian.net/browse/SHOP-12",
            )?;
            // A company's own server may have Jira below a path. In the cloud, a path is a page.
            let own = ["browse", "projects"];
            let end = parts.iter().position(|p| own.contains(p)).unwrap_or(0);
            let end = if host.ends_with(".atlassian.net") {
                0
            } else {
                end
            };
            let below = parts[..end].iter().map(|p| format!("/{p}"));
            let url = format!("{site}{}", below.collect::<String>());
            (Service::Jira, url, key.to_uppercase())
        };
        let project = decoded(&project);
        let name = project.rsplit('/').next().unwrap_or(&project).to_string();
        let new = Connection {
            name,
            service,
            url,
            project,
            user: String::new(),
            query: String::new(),
            token_env: String::new(),
            folders: Vec::new(),
        };
        new.check()?;
        Ok(new)
    }

    /// Whether the token needs the address of an account beside it.
    pub fn wants_user(&self) -> bool {
        self.service == Service::Jira && self.url.ends_with(".atlassian.net")
    }

    /// A token is sent to this address, so nobody on the way may read it.
    pub fn check(&self) -> Result<(), String> {
        let here = |rest: &str| {
            let host = rest.split('/').next().unwrap_or_default();
            let host = host.rsplit_once(':').map_or(host, |(h, _)| h);
            ["localhost", "127.0.0.1"].contains(&host)
        };
        let safe =
            self.url.starts_with("https://") || self.url.strip_prefix("http://").is_some_and(here);
        if !safe {
            return Err(format!(
                "{}: the address has to start with https://, because a token is sent there",
                self.url
            ));
        }
        let odd = |c: char| c.is_whitespace() || c.is_control() || "\"'\\<>@?#".contains(c);
        if self.url.contains(odd) {
            return Err(format!("{} is not the address of a server", self.url));
        }
        if self.project.is_empty() || self.project.contains(|c: char| c.is_control()) {
            return Err(format!("{}: which project?", self.name));
        }
        Ok(())
    }
}

/// `SHOP-12` → `SHOP`.
fn before_number(key: &str) -> &str {
    match key.rsplit_once('-') {
        Some((project, n)) if n.bytes().all(|b| b.is_ascii_digit()) => project,
        _ => key,
    }
}

/// `My%20Shop` → `My Shop`.
fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| text.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(bytes[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).unwrap_or_else(|_| text.into())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn an_address_says_which_tracker_it_is() {
        use Service::*;
        let cases = [
            (
                "https://acme.atlassian.net/browse/SHOP-12",
                Jira,
                "https://acme.atlassian.net",
                "SHOP",
            ),
            (
                "https://acme.atlassian.net/jira/software/c/projects/SHOP/boards/3?x=1",
                Jira,
                "https://acme.atlassian.net",
                "SHOP",
            ),
            (
                "https://it.acme.example/jira/browse/OPS-1",
                Jira,
                "https://it.acme.example/jira",
                "OPS",
            ),
            (
                "https://dev.azure.com/acme/My%20Shop/_boards/board/t/x",
                Azure,
                "https://dev.azure.com/acme",
                "My Shop",
            ),
            (
                "https://acme.visualstudio.com/Shop/_workitems",
                Azure,
                "https://acme.visualstudio.com",
                "Shop",
            ),
            (
                "https://tfs.acme.example/tfs/Main/Shop/_workitems/edit/4",
                Azure,
                "https://tfs.acme.example/tfs/Main",
                "Shop",
            ),
            (
                "https://github.com/acme/shop/issues/7",
                Github,
                "https://api.github.com",
                "acme/shop",
            ),
            (
                "https://github.com/acme/shop.git",
                Github,
                "https://api.github.com",
                "acme/shop",
            ),
            (
                "https://github.acme.example/web/shop",
                Github,
                "https://github.acme.example/api/v3",
                "web/shop",
            ),
            (
                "https://gitlab.com/acme/web/shop/-/issues",
                Gitlab,
                "https://gitlab.com",
                "acme/web/shop",
            ),
            (
                "https://linear.app/acme/team/ENG/active",
                Linear,
                "https://api.linear.app",
                "ENG",
            ),
            (
                "https://linear.app/acme/issue/ENG-5/a-title",
                Linear,
                "https://api.linear.app",
                "ENG",
            ),
        ];
        for (address, service, url, project) in cases {
            let c = Connection::from_address(address).unwrap();
            assert_eq!(
                (c.service, c.url.as_str(), c.project.as_str()),
                (service, url, project),
                "{address}"
            );
        }
        for s in Service::ALL {
            assert_eq!(Connection::from_address(s.example()).unwrap().service, s);
        }
    }

    #[test]
    fn a_token_is_only_sent_where_nobody_reads_along() {
        for bad in [
            "http://jira.acme.example/browse/A-1",
            "https://me:secret@jira.acme.example/browse/A-1",
            "acme.atlassian.net",
            "https://acme.atlassian.net",
            "https://github.com/acme",
            "ftp://acme.example/browse/A-1",
        ] {
            assert!(Connection::from_address(bad).is_err(), "{bad}");
        }
        let local = Connection::from_address("http://127.0.0.1:8080/browse/A-1").unwrap();
        assert_eq!(local.url, "http://127.0.0.1:8080");
        assert!(Connection::from_address("http://127.0.0.1.evil.example/browse/A-1").is_err());
    }

    #[test]
    fn a_tracker_can_belong_to_some_folders() {
        let mut all = Trackers::default();
        let mut shop = Connection::from_address("https://github.com/acme/shop").unwrap();
        shop.folders = vec!["~/code/shop".into()];
        all.add(shop);
        let home = Path::new("/home/me");
        let names = |open: &str| -> Vec<String> {
            let found = all.sources(&[PathBuf::from(open)], Some(home));
            found
                .iter()
                .map(|s| format!("{} {}", s.name(), s.kind()))
                .collect()
        };
        assert_eq!(
            names("/home/me/code/shop/web"),
            ["web this project", "shop GitHub"]
        );
        assert_eq!(names("/home/me/code/shopping"), ["shopping this project"]);
    }

    #[test]
    fn the_file_keeps_what_was_connected() {
        let mut all = Trackers::default();
        let shop = || Connection::from_address("https://github.com/acme/shop").unwrap();
        assert_eq!(all.add(shop()), "shop");
        assert_eq!(all.add(shop()), "shop");
        let other = Connection::from_address("https://gitlab.com/acme/shop").unwrap();
        assert_eq!(all.add(other), "shop 2");
        let (read, warnings) = Trackers::from_yaml(&all.to_yaml().unwrap()).unwrap();
        assert_eq!((read, warnings), (all, Vec::new()));
    }
}
