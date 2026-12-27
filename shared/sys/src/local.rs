//! A private connection between programs of one user on this computer: a door in a folder only
//! that user can read. On Unix it is a socket in the folder. Windows' standard library has no
//! such sockets, so there it is a port of the computer itself; its number is in the folder.
//!
//! Anyone may find a port, so whoever comes proves with a key from the folder that they can
//! read it, and so does whoever opens (see `hefest-term`'s `keep`).

use std::io;
use std::path::Path;

/// The key both sides know, and what the door answers with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub visitor: String,
    pub host: String,
}

const KEY: &str = "key";

/// Letters and digits nobody can guess, `bytes` of them random.
pub fn random(bytes: usize) -> io::Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

impl Key {
    /// A new one, kept in `folder`.
    pub fn make(folder: &Path) -> io::Result<Self> {
        let key = Key {
            visitor: random(32)?,
            host: random(32)?,
        };
        let text = format!("{}\n{}\n", key.visitor, key.host);
        crate::files::create(&folder.join(KEY), text.as_bytes())?;
        Ok(key)
    }

    pub fn read(folder: &Path) -> io::Result<Self> {
        let text = crate::files::read_text(&folder.join(KEY), 1024)?;
        let mut lines = text.lines().map(str::to_string);
        match (lines.next(), lines.next()) {
            (Some(visitor), Some(host)) if visitor.len() == 64 && host.len() == 64 => {
                Ok(Key { visitor, host })
            }
            _ => Err(io::Error::other("the key is not whole")),
        }
    }
}

/// Whether two secrets are the same, in a time that does not tell how much of them is.
pub fn same(a: &str, b: &str) -> bool {
    let differ = a.bytes().zip(b.bytes()).fold(0, |d, (a, b)| d | (a ^ b));
    a.len() == b.len() && differ == 0
}

/// A port of this computer. Only Windows uses it, but it is built and tested everywhere.
#[cfg_attr(not(windows), allow(dead_code))]
mod port {
    use std::io;
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::path::Path;

    const PORT: &str = "port";

    #[derive(Debug)]
    pub struct Door(TcpListener);
    pub type Stream = TcpStream;

    impl Door {
        pub fn open(folder: &Path) -> io::Result<Self> {
            let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
            let port = door.local_addr()?.port().to_string();
            // Whole or not at all: it is looked for while it is made.
            let tmp = crate::files::temp_beside(&folder.join(PORT), port.as_bytes())?;
            std::fs::rename(tmp, folder.join(PORT))?;
            Ok(Self(door))
        }

        pub fn accept(&self) -> io::Result<Stream> {
            let (stream, _) = self.0.accept()?;
            // Keys are small, and each is waited for.
            stream.set_nodelay(true)?;
            Ok(stream)
        }
    }

    pub fn knock(folder: &Path) -> io::Result<Stream> {
        let port = crate::files::read_text(&folder.join(PORT), 16)?;
        let port: u16 = port.trim().parse().map_err(io::Error::other)?;
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
        stream.set_nodelay(true)?;
        Ok(stream)
    }
}

#[cfg(unix)]
mod socket {
    use std::io;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;

    const SOCKET: &str = "s";

    #[derive(Debug)]
    pub struct Door(UnixListener);
    pub type Stream = UnixStream;

    impl Door {
        pub fn open(folder: &Path) -> io::Result<Self> {
            UnixListener::bind(folder.join(SOCKET)).map(Self)
        }

        pub fn accept(&self) -> io::Result<Stream> {
            self.0.accept().map(|(s, _)| s)
        }
    }

    pub fn knock(folder: &Path) -> io::Result<Stream> {
        UnixStream::connect(folder.join(SOCKET))
    }

    /// Unix gives the path of a socket about a hundred bytes.
    pub fn fits(folder: &Path) -> bool {
        let path = folder.join(SOCKET);
        std::os::unix::net::SocketAddr::from_pathname(path).is_ok()
    }
}

#[cfg(windows)]
pub use port::{Door, Stream, knock};
#[cfg(unix)]
pub use socket::{Door, Stream, fits, knock};

/// Whether a door can be made in `folder`.
#[cfg(windows)]
pub fn fits(_: &Path) -> bool {
    true
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn who_knocks_at_a_door_talks_to_who_opened_it() {
        let dir = tempfile::tempdir().unwrap();
        assert!(knock(dir.path()).is_err());
        let door = Door::open(dir.path()).unwrap();
        // In a folder of its own: on Windows both are ports, and a folder has one door.
        let beside = tempfile::tempdir().unwrap();
        let other = port::Door::open(beside.path()).unwrap();
        let mut out = knock(dir.path()).unwrap();
        out.write_all(b"hi").unwrap();
        let mut buf = [0; 2];
        door.accept().unwrap().read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"hi");
        port::knock(beside.path())
            .unwrap()
            .write_all(b"yo")
            .unwrap();
        other.accept().unwrap().read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"yo");
        assert!(fits(dir.path()));
    }

    #[test]
    fn a_key_is_random_and_read_back() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let key = Key::make(a.path()).unwrap();
        assert_eq!(Key::read(a.path()).unwrap(), key);
        assert_ne!(Key::make(b.path()).unwrap(), key);
        // One that is there is not written over.
        assert!(Key::make(a.path()).is_err());
        assert!(same(&key.host, &key.host) && !same(&key.host, &key.visitor));
        assert!(!same("ab", "abc") && !same("", "a"));
    }
}
