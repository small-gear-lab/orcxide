//! A client of the Language Server Protocol, for the servers that are installed: nothing is downloaded.
//!
//! What is sent is written by a thread of its own, so that a server that does not read never stops the window, and
//! what it says is read by another. Until the server has answered `initialize`, what is sent waits.

use crate::json_schemas::Schemas;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};

/// The id of `initialize`; the requests come after it.
const INITIALIZE: i64 = 0;
/// No message of a server is larger.
const LARGEST: usize = 64 * 1024 * 1024;

/// A language server: the program, and the name of the language for each extension it takes.
pub struct Server {
    pub program: &'static str,
    languages: &'static [(&'static str, &'static str)],
}

/// The servers of the languages that Orca's editor knows, under the names their packages install.
const SERVERS: [Server; 4] = [
    Server {
        program: "typescript-language-server",
        languages: &[
            ("ts", "typescript"),
            ("mts", "typescript"),
            ("cts", "typescript"),
            ("tsx", "typescriptreact"),
            ("js", "javascript"),
            ("mjs", "javascript"),
            ("cjs", "javascript"),
            ("jsx", "javascriptreact"),
        ],
    },
    Server {
        program: "vscode-json-language-server",
        languages: &[("json", "json"), ("jsonc", "jsonc")],
    },
    Server {
        program: "vscode-css-language-server",
        languages: &[("css", "css"), ("scss", "scss"), ("less", "less")],
    },
    Server {
        program: "vscode-html-language-server",
        languages: &[("html", "html"), ("htm", "html")],
    },
];

/// The server for a file, with the name of its language.
pub fn server_for(path: &Path) -> Option<(&'static Server, &'static str)> {
    let extension = path.extension()?.to_str()?.to_lowercase();
    SERVERS.iter().find_map(|server| {
        let (_, language) = server.languages.iter().find(|(e, _)| *e == extension)?;
        Some((server, *language))
    })
}

/// Where `program` is in the search path.
pub fn installed(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(program))
        .find(|candidate| candidate.is_file())
}

/// What a server is told at its start, so that it fetches nothing by itself and runs nothing of the workspace.
fn options(program: &Path) -> Value {
    let name = program
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    match name {
        "typescript-language-server" => {
            // The TypeScript installed beside the server, so that the one inside the workspace is not run.
            let beside = program.canonicalize().ok().and_then(|real| {
                real.ancestors()
                    .map(|up| up.join("typescript/lib/tsserver.js"))
                    .find(|file| file.is_file())
            });
            json!({
                "disableAutomaticTypingAcquisition": true,
                "tsserver": beside.map_or_else(|| json!({}), |path| json!({ "path": path })),
            })
        }
        // Without "http" and "https", the server asks this client for such a schema, which refuses.
        "vscode-json-language-server" => json!({ "handledSchemaProtocols": ["file"] }),
        _ => json!({}),
    }
}

#[derive(Default)]
struct State {
    ready: bool,
    closed: bool,
    /// What waits for the server to be ready.
    waiting: Vec<Value>,
    answers: HashMap<i64, async_channel::Sender<Value>>,
    next: i64,
    /// For each address, how often something was said of it, and what is wrong there.
    wrong: HashMap<String, (u64, Vec<lsp_types::Diagnostic>)>,
    /// The characters after which the server offers completions.
    triggers: Vec<String>,
    /// The documents that are open: how many editors have each, its version and its text.
    open: HashMap<String, (usize, i32, String)>,
    /// Where the schemas of the network that the server asks for are from.
    schemas: Option<Arc<Schemas>>,
    /// The schema of the catalog for a document, by the address of the document.
    associated: std::collections::BTreeMap<String, String>,
}

pub struct Client {
    out: Sender<Value>,
    state: Arc<Mutex<State>>,
    child: Option<Child>,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

fn frame(to: &mut impl Write, message: &Value) -> std::io::Result<()> {
    let body = message.to_string();
    write!(to, "Content-Length: {}\r\n\r\n{body}", body.len())?;
    to.flush()
}

/// The next message of the server; nothing when it has closed or says what cannot be read.
fn read(from: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if from.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; length.filter(|&length| length <= LARGEST)?];
    from.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn notification(method: &str, params: &Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

/// Take what the server says.
fn hear(message: &Value, state: &Mutex<State>, out: &Sender<Value>) {
    let method = message.get("method").and_then(Value::as_str);
    let id = message.get("id").cloned();
    match (method, id) {
        // A request of the server. It gets an answer, so that it does not wait.
        (Some(method), Some(id)) => {
            let mut answer = json!({ "jsonrpc": "2.0", "id": id });
            match method {
                "workspace/configuration" => {
                    let items = message["params"]["items"].as_array().map_or(0, Vec::len);
                    answer["result"] = json!(vec![Value::Null; items]);
                }
                // A schema on the network, which the server leaves to this client.
                "vscode/content" => {
                    let asked = message["params"][0].as_str();
                    let asked = asked
                        .or_else(|| message["params"].as_str())
                        .map(str::to_owned);
                    let schemas = lock(state).schemas.clone();
                    let out = out.clone();
                    // Downloading waits, and what the server says meanwhile is to be heard.
                    std::thread::spawn(move || {
                        let found = asked.zip(schemas).map_or_else(
                            || Err("refused".to_owned()),
                            |(url, schemas)| schemas.fetch(&url),
                        );
                        match found {
                            Ok(text) => answer["result"] = json!(&*text),
                            Err(why) => answer["error"] = json!({ "code": -32000, "message": why }),
                        }
                        let _ = out.send(answer);
                    });
                    return;
                }
                _ => answer["result"] = Value::Null,
            }
            let _ = out.send(answer);
        }
        (Some("textDocument/publishDiagnostics"), None) => {
            let params = message.get("params").cloned().unwrap_or_default();
            if let Ok(said) = serde_json::from_value::<lsp_types::PublishDiagnosticsParams>(params)
            {
                let mut state = lock(state);
                let entry = state.wrong.entry(said.uri.as_str().to_owned()).or_default();
                entry.0 += 1;
                entry.1 = said.diagnostics;
                drop(state);
            }
        }
        (None, Some(id)) => {
            let result = message.get("result").cloned().unwrap_or_default();
            let mut state = lock(state);
            if id.as_i64() == Some(INITIALIZE) {
                let provider = &result["capabilities"]["completionProvider"];
                state.triggers = provider["triggerCharacters"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c.as_str().map(str::to_owned))
                    .collect();
                state.ready = true;
                let _ = out.send(notification("initialized", &json!({})));
                for waiting in std::mem::take(&mut state.waiting) {
                    let _ = out.send(waiting);
                }
            } else if let Some(to) = id.as_i64().and_then(|id| state.answers.remove(&id)) {
                let _ = to.try_send(result);
            }
        }
        _ => {}
    }
}

impl Client {
    /// Speak with a server that reads `writer` and writes `reader`, for the files under `root`.
    pub fn over(
        reader: impl Read + Send + 'static,
        mut writer: impl Write + Send + 'static,
        root: &Path,
        options: &Value,
        child: Option<Child>,
    ) -> Arc<Self> {
        let state = Arc::new(Mutex::new(State::default()));
        let (out, queued) = channel::<Value>();
        std::thread::spawn(move || {
            while let Ok(message) = queued.recv() {
                if frame(&mut writer, &message).is_err() {
                    break;
                }
            }
        });
        let root_uri = crate::browser::address::address(&root.to_string_lossy());
        let _ = out.send(json!({
            "jsonrpc": "2.0",
            "id": INITIALIZE,
            "method": "initialize",
            "params": {
                "processId": std::process::id(),
                "rootUri": root_uri,
                "workspaceFolders": [{ "uri": root_uri, "name": "workspace" }],
                "initializationOptions": options,
                "capabilities": {
                    "textDocument": {
                        "synchronization": {},
                        "completion": { "completionItem": { "snippetSupport": false } },
                        "hover": { "contentFormat": ["markdown", "plaintext"] },
                        "definition": { "linkSupport": true },
                        "publishDiagnostics": {},
                    },
                    "workspace": { "configuration": true, "workspaceFolders": true },
                },
            },
        }));
        std::thread::spawn({
            let (state, out) = (state.clone(), out.clone());
            move || {
                let mut reader = BufReader::new(reader);
                while let Some(message) = read(&mut reader) {
                    hear(&message, &state, &out);
                }
                let mut state = lock(&state);
                state.closed = true;
                state.answers.clear();
            }
        });
        Arc::new(Self { out, state, child })
    }

    /// Start the server `program` for the files under `root`.
    pub fn start(program: &Path, root: &Path) -> Option<Arc<Self>> {
        let mut child = Command::new(program)
            .arg("--stdio")
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let (reader, writer) = (child.stdout.take()?, child.stdin.take()?);
        Some(Self::over(
            reader,
            writer,
            root,
            &options(program),
            Some(child),
        ))
    }

    fn send(&self, state: &mut State, message: Value) {
        if state.ready {
            let _ = self.out.send(message);
        } else {
            state.waiting.push(message);
        }
    }

    /// The result comes on the channel; the channel closes when the server does.
    pub fn request(&self, method: &str, params: &Value) -> async_channel::Receiver<Value> {
        let (to, from) = async_channel::bounded(1);
        let mut state = lock(&self.state);
        if !state.closed {
            state.next += 1;
            let id = state.next;
            state.answers.insert(id, to);
            let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
            self.send(&mut state, message);
        }
        drop(state);
        from
    }

    pub fn set_schemas(&self, schemas: Arc<Schemas>) {
        lock(&self.state).schemas = Some(schemas);
    }

    /// Have the document at `uri` checked against the schema at `schema`.
    pub fn associate(&self, uri: &str, schema: &str) {
        let mut state = lock(&self.state);
        state.associated.insert(uri.to_owned(), schema.to_owned());
        let all: Vec<Value> = state
            .associated
            .iter()
            .map(|(uri, schema)| json!({ "uri": schema, "fileMatch": [uri] }))
            .collect();
        self.send(
            &mut state,
            notification("json/schemaAssociations", &json!([all])),
        );
        drop(state);
    }

    /// Whether it answers yet. A server that reads its project for the first time takes a while.
    pub fn ready(&self) -> bool {
        let state = lock(&self.state);
        state.ready && !state.closed
    }

    pub fn triggers(&self, typed: &str) -> bool {
        lock(&self.state).triggers.iter().any(|t| t == typed)
    }

    /// What is wrong in the document at `uri`, when something new was said since `seen`.
    pub fn wrong(&self, uri: &str, seen: u64) -> Option<(u64, Vec<lsp_types::Diagnostic>)> {
        lock(&self.state)
            .wrong
            .get(uri)
            .filter(|(count, _)| *count != seen)
            .cloned()
    }

    /// Tell the server of one more editor of a document.
    pub fn open(&self, uri: &str, language: &str, text: &str) {
        let mut state = lock(&self.state);
        if let Some(open) = state.open.get_mut(uri) {
            open.0 += 1;
            drop(state);
            self.change(uri, text);
            return;
        }
        state.open.insert(uri.to_owned(), (1, 1, text.to_owned()));
        let params = json!({ "textDocument": { "uri": uri, "languageId": language, "version": 1, "text": text } });
        self.send(&mut state, notification("textDocument/didOpen", &params));
        drop(state);
    }

    /// The whole text of an open document, when it is not what the server has.
    pub fn change(&self, uri: &str, text: &str) {
        let mut state = lock(&self.state);
        let Some(open) = state.open.get_mut(uri).filter(|open| open.2 != text) else {
            return;
        };
        open.1 += 1;
        text.clone_into(&mut open.2);
        let params = json!({
            "textDocument": { "uri": uri, "version": open.1 },
            "contentChanges": [{ "text": text }],
        });
        self.send(&mut state, notification("textDocument/didChange", &params));
        drop(state);
    }

    /// An editor of a document is gone; the server is told with the last one.
    pub fn close(&self, uri: &str) {
        let mut state = lock(&self.state);
        let Some(open) = state.open.get_mut(uri) else {
            return;
        };
        open.0 -= 1;
        if open.0 > 0 {
            return;
        }
        state.open.remove(uri);
        state.wrong.remove(uri);
        let params = json!({ "textDocument": { "uri": uri } });
        self.send(&mut state, notification("textDocument/didClose", &params));
        drop(state);
    }
}

/// The server goes with the last file that it was started for.
impl Drop for Client {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
pub mod tests {
    use std::io::{BufReader, PipeReader, PipeWriter};
    use std::path::Path;
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::{Client, frame, read, server_for};

    /// The other end of a client: what a server would read and write.
    pub struct Fake {
        from: BufReader<PipeReader>,
        to: PipeWriter,
    }

    impl Fake {
        pub fn start() -> (Arc<Client>, Self) {
            let (server_reads, client_writes) = std::io::pipe().unwrap();
            let (client_reads, server_writes) = std::io::pipe().unwrap();
            let client = Client::over(
                client_reads,
                client_writes,
                Path::new("/w"),
                &json!({}),
                None,
            );
            let fake = Self {
                from: BufReader::new(server_reads),
                to: server_writes,
            };
            (client, fake)
        }

        pub fn heard(&mut self) -> Value {
            read(&mut self.from).unwrap()
        }

        /// The next message with `method`, skipping the others.
        pub fn until(&mut self, method: &str) -> Value {
            loop {
                let message = self.heard();
                if message["method"] == method {
                    return message;
                }
            }
        }

        pub fn say(&mut self, mut message: Value) {
            message["jsonrpc"] = json!("2.0");
            frame(&mut self.to, &message).unwrap();
        }

        pub fn answer_initialize(&mut self) {
            let asked = self.until("initialize");
            let capabilities = json!({ "completionProvider": { "triggerCharacters": ["."] } });
            self.say(json!({ "id": asked["id"], "result": { "capabilities": capabilities } }));
        }
    }

    #[test]
    fn a_server_gets_the_schemas_of_the_catalog_and_of_the_network_through_the_client() {
        let (client, mut server) = Fake::start();
        client.set_schemas(Arc::default());
        server.answer_initialize();
        client.associate("file:///w/a.json", "https://example.com/s.json");
        let said = server.until("json/schemaAssociations");
        assert_eq!(
            said["params"],
            json!([[{ "uri": "https://example.com/s.json", "fileMatch": ["file:///w/a.json"] }]])
        );
        // A test downloads nothing, so what is refused is what is told.
        server
            .say(json!({ "id": 3, "method": "vscode/content", "params": ["https://localhost/s"] }));
        let answer = server.heard();
        assert_eq!(answer["id"], 3);
        assert_eq!(
            answer["error"]["message"],
            "Remote JSON schema host is not allowed"
        );
    }

    #[test]
    fn what_is_sent_waits_for_the_server_and_answers_reach_who_asked() {
        let (client, mut server) = Fake::start();
        client.open("file:///w/a.ts", "typescript", "a");
        client.open("file:///w/a.ts", "typescript", "ab");
        let asked = client.request("textDocument/hover", &json!({}));
        assert!(!client.ready());
        server.answer_initialize();
        assert_eq!(server.heard()["method"], "initialized");
        assert_eq!(server.heard()["method"], "textDocument/didOpen");
        let changed = server.heard();
        assert_eq!(changed["params"]["contentChanges"][0]["text"], "ab");
        assert_eq!(changed["params"]["textDocument"]["version"], 2);
        let hover = server.heard();
        assert!(client.ready() && client.triggers("."));

        server.say(json!({ "id": 7, "method": "workspace/configuration", "params": { "items": [{}, {}] } }));
        assert_eq!(server.heard()["result"], json!([null, null]));
        let range =
            json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } });
        server.say(json!({
            "method": "textDocument/publishDiagnostics",
            "params": { "uri": "file:///w/a.ts", "diagnostics": [{ "range": range, "message": "no" }] },
        }));
        server.say(json!({ "id": hover["id"], "result": "found" }));
        assert_eq!(asked.recv_blocking().unwrap(), "found");
        let (seen, wrong) = client.wrong("file:///w/a.ts", 0).unwrap();
        assert_eq!(wrong[0].message, "no");
        assert!(client.wrong("file:///w/a.ts", seen).is_none());

        // The first editor that goes leaves the document open.
        client.close("file:///w/a.ts");
        client.close("file:///w/a.ts");
        assert_eq!(server.heard()["method"], "textDocument/didClose");
        drop(server);
        assert!(
            client
                .request("textDocument/hover", &json!({}))
                .recv_blocking()
                .is_err()
        );
    }

    #[test]
    fn each_language_has_its_server() {
        let language = |name: &str| server_for(Path::new(name)).map(|(s, l)| (s.program, l));
        assert_eq!(
            language("a.TSX"),
            Some(("typescript-language-server", "typescriptreact"))
        );
        assert_eq!(
            language("a.scss"),
            Some(("vscode-css-language-server", "scss"))
        );
        assert_eq!(language("a.rs"), None);
    }
}
