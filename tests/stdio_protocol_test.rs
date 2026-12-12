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

fn send(stdin: &mut impl Write, request: serde_json::Value) {
    writeln!(stdin, "{request}").unwrap();
}

/// Reads stdout lines until the response with `id`; every line must be JSON.
fn response_for(
    lines: &mut impl Iterator<Item = std::io::Result<String>>,
    id: u64,
) -> serde_json::Value {
    for line in lines {
        let line = line.unwrap();
        let message: serde_json::Value = serde_json::from_str(&line)
            .unwrap_or_else(|_| panic!("non-protocol line on stdout: {line}"));
        if message["id"] == id {
            return message;
        }
    }
    panic!("no response with id {id}");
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

    let mut child = Command::new(env!("CARGO_BIN_EXE_ast-grep-mcp"))
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();

    send(
        &mut stdin,
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}),
    );
    response_for(&mut lines, 1);
    send(
        &mut stdin,
        serde_json::json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    );

    send(
        &mut stdin,
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"file_replace","arguments":{"path_pattern":"sample.js","pattern":"console.log($A)","replacement":"console.warn($A)","language":"javascript"}}}),
    );
    let dry = response_for(&mut lines, 2);
    let content = dry["result"]["content"].as_array().unwrap();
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
    let link = content
        .iter()
        .find(|c| c["type"] == "resource_link")
        .expect("resource_link block");
    let uri = link["uri"].as_str().unwrap().to_string();

    send(
        &mut stdin,
        serde_json::json!({"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":uri}}),
    );
    let read = response_for(&mut lines, 3);
    let diff = read["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(diff.contains("+console.warn('a');"), "{diff}");
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("console.log('a')"),
        "dry run must not write"
    );

    send(
        &mut stdin,
        serde_json::json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"file_replace","arguments":{"preview_id":preview_id}}}),
    );
    let applied = response_for(&mut lines, 4);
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

    drop(stdin);
    child.kill().ok();
    child.wait().ok();
}
