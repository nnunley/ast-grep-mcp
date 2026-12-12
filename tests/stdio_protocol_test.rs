//! Stdout carries the MCP protocol, so the server must never print anything else there.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// A running server whose child is killed and reaped when the test ends, pass or fail.
struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<std::io::Result<String>>,
}

impl Server {
    fn start(dir: &std::path::Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ast-grep-mcp"))
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().unwrap();
        let (sender, lines) = channel();
        // The reader ends when the child is killed and its stdout closes.
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            stdin,
            lines,
        }
    }

    fn send(&mut self, request: serde_json::Value) {
        writeln!(self.stdin.as_mut().unwrap(), "{request}").unwrap();
    }

    /// Reads stdout lines until the response with `id`; every line must be JSON.
    fn response_for(&mut self, id: u64) -> serde_json::Value {
        loop {
            let line = match self.lines.recv_timeout(READ_TIMEOUT) {
                Ok(line) => line.unwrap(),
                Err(RecvTimeoutError::Timeout) => {
                    panic!("timed out after {READ_TIMEOUT:?} waiting for the response with id {id}")
                }
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("server closed stdout before the response with id {id}")
                }
            };
            let message: serde_json::Value = serde_json::from_str(&line)
                .unwrap_or_else(|_| panic!("non-protocol line on stdout: {line}"));
            if message["id"] == id {
                return message;
            }
        }
    }

    fn initialize(&mut self, protocol_version: &str) {
        self.send(
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":protocol_version,"capabilities":{},"clientInfo":{"name":"test","version":"0"}}}),
        );
        self.response_for(1);
        self.send(serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stdin.take();
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

#[test]
fn test_stdout_carries_only_json_rpc() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join("sample.js"), "console.log('a');\n").unwrap();
    let mut server = Server::start(dir.path());

    server.initialize("2025-06-18");
    server.send(
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"file_replace","arguments":{"path_pattern":"sample.js","pattern":"console.log($A)","replacement":"console.warn($A)","language":"javascript"}}}),
    );

    let response = server.response_for(2);
    assert!(response["result"].is_object(), "{response}");
}

/// The dry-run result's content blocks and the preview_id from its JSON block.
fn dry_run_content(server: &mut Server, id: u64) -> (Vec<serde_json::Value>, String) {
    server.send(
        serde_json::json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"file_replace","arguments":{"path_pattern":"sample.js","pattern":"console.log($A)","replacement":"console.warn($A)","language":"javascript"}}}),
    );
    let dry = server.response_for(id);
    let content = dry["result"]["content"].as_array().unwrap().clone();
    let json_block = content
        .iter()
        .find(|c| c["type"] == "text" && c["text"].as_str().is_some_and(|t| t.starts_with('{')))
        .expect("json block");
    let structured: serde_json::Value =
        serde_json::from_str(json_block["text"].as_str().unwrap()).unwrap();
    let preview_id = structured["preview_id"]
        .as_str()
        .expect("preview_id")
        .to_string();
    (content, preview_id)
}

#[test]
fn test_old_protocol_dry_run_has_no_resource_link() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join("sample.js"), "console.log('a');\n").unwrap();
    let mut server = Server::start(dir.path());

    server.initialize("2025-03-26");
    let (content, preview_id) = dry_run_content(&mut server, 2);

    assert!(!preview_id.is_empty());
    assert!(
        !content.iter().any(|c| c["type"] == "resource_link"),
        "{content:?}"
    );
}

#[test]
fn test_preview_read_apply_over_stdio() {
    let dir = tempfile::TempDir::new().unwrap();
    let fixture = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/sample.js"
    ))
    .unwrap();
    let file = dir.path().join("sample.js");
    std::fs::write(&file, format!("{fixture}console.log('a');\n")).unwrap();
    let mut server = Server::start(dir.path());

    server.initialize("2025-06-18");
    let (content, preview_id) = dry_run_content(&mut server, 2);
    let link = content
        .iter()
        .find(|c| c["type"] == "resource_link")
        .expect("resource_link block");
    let uri = link["uri"].as_str().unwrap().to_string();

    server.send(
        serde_json::json!({"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":uri}}),
    );
    let read = server.response_for(3);
    let diff = read["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(diff.contains("+console.warn('a');"), "{diff}");
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("console.log('a')"),
        "dry run must not write"
    );

    server.send(
        serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"file_replace","arguments":{"preview_id":preview_id}}}),
    );
    let applied = server.response_for(4);
    assert!(applied["result"]["isError"] != true, "{applied}");
    assert!(
        !applied["result"]["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["type"] == "resource_link")
    );
    let after = std::fs::read_to_string(&file).unwrap();
    assert!(
        after.contains("console.warn('a');") && !after.contains("console.log"),
        "{after}"
    );
}
