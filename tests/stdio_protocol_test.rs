//! Stdout carries the MCP protocol, so the server must never print anything else there.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn test_stdout_carries_only_json_rpc() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join("sample.js"), "console.log('a');\n").unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_ast-grep-mcp"))
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let requests = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"file_replace","arguments":{"path_pattern":"sample.js","pattern":"console.log($A)","replacement":"console.warn($A)","language":"javascript"}}}"#,
    ];
    let mut stdin = child.stdin.take().unwrap();
    for request in requests {
        writeln!(stdin, "{request}").unwrap();
    }

    let mut saw_tool_response = false;
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        let message: serde_json::Value = serde_json::from_str(&line)
            .unwrap_or_else(|_| panic!("non-protocol line on stdout: {line}"));
        if message["id"] == 2 {
            saw_tool_response = true;
            break;
        }
    }

    drop(stdin);
    child.kill().ok();
    child.wait().ok();
    assert!(saw_tool_response, "no response to the file_replace call");
}
