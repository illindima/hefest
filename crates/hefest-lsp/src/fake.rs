//! A tiny in-process language server for tests: no real server ever runs in Hefest's
//! tests. It agrees to UTF-8 columns, asks for configuration once (to check the client
//! answers), and publishes whatever `diagnose` returns for each opened or changed text.

use std::io::{self, BufReader, Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};

use crate::client::{Client, OnEvent};
use crate::transport::{read_message, write_message};

/// One end of an in-memory byte pipe.
#[derive(Debug)]
pub struct PipeWriter(Sender<Vec<u8>>);

#[derive(Debug)]
pub struct PipeReader {
    rx: Receiver<Vec<u8>>,
    buf: Vec<u8>,
    at: usize,
}

pub fn pipe() -> (PipeReader, PipeWriter) {
    let (tx, rx) = mpsc::channel();
    (
        PipeReader {
            rx,
            buf: Vec::new(),
            at: 0,
        },
        PipeWriter(tx),
    )
}

impl Write for PipeWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0
            .send(data.to_vec())
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for PipeReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.at >= self.buf.len() {
            match self.rx.recv() {
                Ok(chunk) => {
                    self.buf = chunk;
                    self.at = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len() - self.at);
        out[..n].copy_from_slice(&self.buf[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

type Diagnose = dyn Fn(&str, &str) -> Vec<Value> + Send + Sync;

/// A fake server: every connection gets its own thread.
#[derive(Clone)]
pub struct Server {
    diagnose: Arc<Diagnose>,
    methods: Arc<Mutex<Vec<String>>>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("fake::Server").finish_non_exhaustive()
    }
}

impl Server {
    /// `diagnose(uri, text)` gives the LSP diagnostics for a document's text.
    pub fn start(diagnose: impl Fn(&str, &str) -> Vec<Value> + Send + Sync + 'static) -> Self {
        Server {
            diagnose: Arc::new(diagnose),
            methods: Arc::default(),
        }
    }

    /// The methods received so far, in order (`workspace/configuration:answered` when the
    /// client answered that request).
    pub fn methods(&self) -> Vec<String> {
        self.methods
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn connect(&self, root: &Path, on_event: OnEvent) -> Client {
        let (client_reads, server_writes) = pipe();
        let (server_reads, client_writes) = pipe();
        let me = self.clone();
        std::thread::spawn(move || me.serve(server_reads, server_writes));
        Client::connect(client_reads, client_writes, root, on_event)
    }

    fn log(&self, what: &str) {
        self.methods
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(what.to_string());
    }

    fn serve(&self, reader: PipeReader, mut out: PipeWriter) {
        let mut reader = BufReader::new(reader);
        while let Ok(Some(msg)) = read_message(&mut reader) {
            let method = msg["method"].as_str().unwrap_or_default();
            if method.is_empty() {
                if msg["id"] == "cfg" {
                    self.log("workspace/configuration:answered");
                }
                continue;
            }
            self.log(method);
            match method {
                "initialize" => {
                    let ask = json!({"jsonrpc": "2.0", "id": "cfg", "method": "workspace/configuration",
                                     "params": {"items": [{"section": "fake"}]}});
                    let reply = json!({"jsonrpc": "2.0", "id": msg["id"], "result": {
                        "capabilities": {"positionEncoding": "utf-8", "textDocumentSync": 1}
                    }});
                    if write_message(&mut out, &ask).is_err()
                        || write_message(&mut out, &reply).is_err()
                    {
                        return;
                    }
                }
                "textDocument/didOpen" | "textDocument/didChange" => {
                    let doc = &msg["params"]["textDocument"];
                    let uri = doc["uri"].as_str().unwrap_or_default();
                    let text = if method == "textDocument/didOpen" {
                        doc["text"].as_str()
                    } else {
                        msg["params"]["contentChanges"][0]["text"].as_str()
                    }
                    .unwrap_or_default();
                    let publish = json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
                        "params": {"uri": uri, "version": doc["version"],
                                   "diagnostics": (self.diagnose)(uri, text)}});
                    if write_message(&mut out, &publish).is_err() {
                        return;
                    }
                }
                "exit" => return,
                _ => {}
            }
        }
    }
}
