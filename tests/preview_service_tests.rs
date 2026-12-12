//! Dry runs store previews, page by size, and show real samples.

use ast_grep_mcp::ast_grep_service::AstGrepService;
use ast_grep_mcp::config::ServiceConfig;
use ast_grep_mcp::preview::PAGE_BYTE_BUDGET;
use ast_grep_mcp::rules::RuleReplaceParam;
use ast_grep_mcp::types::*;
use std::collections::HashSet;
use std::fs;
use tempfile::TempDir;

fn service_in(dir: &TempDir) -> AstGrepService {
    AstGrepService::with_config(ServiceConfig {
        root_directories: vec![dir.path().to_path_buf()],
        ..Default::default()
    })
}

fn replace_param() -> FileReplaceParam {
    FileReplaceParam {
        path_pattern: "**/*.js".to_string(),
        pattern: "console.log($A)".to_string(),
        replacement: "logger.debug($A)".to_string(),
        language: "javascript".to_string(),
        dry_run: true,
        ..Default::default()
    }
}

/// A JS file of `bytes` bytes holding one match: a long comment line plus a console.log call.
fn write_js(dir: &TempDir, name: &str, bytes: usize) {
    let content = format!("// {}\nconsole.log('x');\n", "x".repeat(bytes));
    fs::write(dir.path().join(name), content).unwrap();
}

#[tokio::test]
async fn test_dry_run_stores_preview_with_real_samples() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.js"), "console.log('a');\n").unwrap();
    let service = service_in(&dir);

    let result = service.file_replace(replace_param()).await.unwrap();

    let id = result.preview_id.expect("preview id");
    let preview = service.previews().get(&id).unwrap();
    assert_eq!(preview.files.len(), 1);
    assert_eq!(preview.files[0].new_content, "logger.debug('a');\n");
    assert_eq!(
        result.summary_results[0].sample_changes[0].new_text,
        "logger.debug('a')"
    );
    assert!(result.summary_results[0].file_hash.starts_with("sha256:"));
}

#[tokio::test]
async fn test_dry_run_without_changes_stores_nothing() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.js"), "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let mut param = replace_param();
    param.pattern = "alert($A)".to_string();

    let result = service.file_replace(param).await.unwrap();

    assert!(result.preview_id.is_none());
    assert!(service.previews().live().is_empty());
}

#[tokio::test]
async fn test_real_run_stores_no_preview_and_writes() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.js"), "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let mut param = replace_param();
    param.dry_run = false;

    let result = service.file_replace(param).await.unwrap();

    assert!(result.preview_id.is_none());
    assert!(service.previews().live().is_empty());
    assert_eq!(
        fs::read_to_string(dir.path().join("a.js")).unwrap(),
        "logger.debug('a');\n"
    );
    assert!(result.summary_results[0].file_hash.starts_with("sha256:"));
}

#[tokio::test]
async fn test_rule_replace_samples_substitute_variables() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.js"), "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let rule =
        "id: r\nlanguage: javascript\nrule:\n  pattern: console.log($A)\nfix: logger.debug($A)\n";

    let result = service
        .rule_replace(RuleReplaceParam {
            rule_config: rule.to_string(),
            path_pattern: Some("**/*.js".to_string()),
            max_results: 100,
            max_file_size: 50 * 1024 * 1024,
            dry_run: true,
            summary_only: false,
            cursor: None,
            preview_id: None,
        })
        .await
        .unwrap();

    assert_eq!(
        result.file_results[0].changes[0].new_text,
        "logger.debug('a')"
    );
    let id = result.preview_id.expect("preview id");
    let preview = service.previews().get(&id).unwrap();
    assert_eq!(preview.files[0].new_content, "logger.debug('a');\n");
}

#[tokio::test]
async fn test_page_stops_at_size_budget_and_resumes() {
    let dir = TempDir::new().unwrap();
    for name in ["a.js", "b.js", "c.js"] {
        // original + new just over half the budget
        write_js(&dir, name, PAGE_BYTE_BUDGET / 4 + 1024);
    }
    let service = service_in(&dir);

    let first = service.file_replace(replace_param()).await.unwrap();
    assert!(first.stopped_at_size_limit);
    let cursor = first.next_cursor.clone().unwrap();
    assert!(!cursor.is_complete);
    assert!(cursor.last_file_path.ends_with("a.js"));

    let mut seen = HashSet::new();
    let mut result = first;
    for _ in 0..5 {
        let id = result.preview_id.clone().expect("preview id");
        for file in service.previews().get(&id).unwrap().files {
            assert!(seen.insert(file.path), "file previewed twice");
        }
        let cursor = result.next_cursor.clone().unwrap();
        if cursor.is_complete {
            break;
        }
        let mut param = replace_param();
        param.cursor = Some(CursorParam {
            last_file_path: cursor.last_file_path,
            is_complete: false,
        });
        result = service.file_replace(param).await.unwrap();
    }
    assert_eq!(seen.len(), 3, "every file lands in exactly one preview");
}

#[tokio::test]
async fn test_file_over_budget_is_skipped() {
    let dir = TempDir::new().unwrap();
    write_js(&dir, "a.js", PAGE_BYTE_BUDGET / 2 + 1024);
    fs::write(dir.path().join("b.js"), "console.log('b');\n").unwrap();
    let service = service_in(&dir);

    let result = service.file_replace(replace_param()).await.unwrap();

    assert_eq!(result.skipped_files.len(), 1);
    assert!(result.skipped_files[0].file_path.ends_with("a.js"));
    assert!(result.skipped_files[0].stored_bytes > PAGE_BYTE_BUDGET);
    let preview = service
        .previews()
        .get(result.preview_id.as_deref().unwrap())
        .unwrap();
    assert_eq!(preview.files.len(), 1);
    assert!(preview.files[0].path.ends_with("b.js"));
}

fn apply_param(id: &str) -> FileReplaceParam {
    serde_json::from_value(serde_json::json!({ "preview_id": id, "dry_run": false })).unwrap()
}

async fn preview_id(service: &AstGrepService) -> String {
    service
        .file_replace(replace_param())
        .await
        .unwrap()
        .preview_id
        .expect("preview id")
}

#[tokio::test]
async fn test_apply_writes_exactly_the_preview() {
    let dir = TempDir::new().unwrap();
    let a = dir.path().join("a.js");
    fs::write(&a, "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let id = preview_id(&service).await;

    let result = service.file_replace(apply_param(&id)).await.unwrap();

    assert_eq!(fs::read_to_string(&a).unwrap(), "logger.debug('a');\n");
    assert!(service.previews().get(&id).is_none());
    assert!(!result.dry_run);
    assert_eq!(result.preview_id.as_deref(), Some(id.as_str()));
    assert_eq!(result.files_with_changes, 1);
    assert_eq!(result.total_changes, 1);
    assert_eq!(result.summary_results.len(), 1);
    assert!(result.summary_results[0].file_path.ends_with("a.js"));
}

#[tokio::test]
async fn test_apply_refuses_after_external_edit() {
    let dir = TempDir::new().unwrap();
    let a = dir.path().join("a.js");
    let b = dir.path().join("b.js");
    fs::write(&a, "console.log('a');\n").unwrap();
    fs::write(&b, "console.log('b');\n").unwrap();
    let service = service_in(&dir);
    let id = preview_id(&service).await;
    fs::write(&a, "changed\n").unwrap();

    let err = service
        .file_replace(apply_param(&id))
        .await
        .unwrap_err()
        .to_string();

    assert!(
        err.contains("a.js") && err.contains("dry run again"),
        "{err}"
    );
    assert!(!err.contains("b.js"), "{err}");
    assert_eq!(fs::read_to_string(&a).unwrap(), "changed\n");
    assert_eq!(fs::read_to_string(&b).unwrap(), "console.log('b');\n");
    assert!(service.previews().get(&id).is_some());
}

#[tokio::test]
async fn test_apply_refuses_when_file_was_deleted() {
    let dir = TempDir::new().unwrap();
    let a = dir.path().join("a.js");
    fs::write(&a, "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let id = preview_id(&service).await;
    fs::remove_file(&a).unwrap();

    let err = service
        .file_replace(apply_param(&id))
        .await
        .unwrap_err()
        .to_string();

    assert!(
        err.contains("a.js") && err.contains("dry run again"),
        "{err}"
    );
    assert!(!a.exists());
}

#[tokio::test]
async fn test_second_apply_of_same_id_fails() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.js"), "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let id = preview_id(&service).await;
    service.file_replace(apply_param(&id)).await.unwrap();

    let err = service
        .file_replace(apply_param(&id))
        .await
        .unwrap_err()
        .to_string();

    assert!(err.contains("expired or never existed"), "{err}");
}

#[tokio::test]
async fn test_two_previews_of_same_file() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.js"), "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let first = preview_id(&service).await;
    let second = preview_id(&service).await;
    service.file_replace(apply_param(&first)).await.unwrap();

    let err = service
        .file_replace(apply_param(&second))
        .await
        .unwrap_err()
        .to_string();

    assert!(
        err.contains("a.js") && err.contains("dry run again"),
        "{err}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_concurrent_applies_of_same_file_write_exactly_one() {
    for round in 0..20 {
        let dir = TempDir::new().unwrap();
        let a = dir.path().join("a.js");
        fs::write(&a, "console.log('a');\n").unwrap();
        let service = service_in(&dir);
        let first = preview_id(&service).await;
        let mut other = replace_param();
        other.replacement = "logger.warn($A)".to_string();
        let second = service
            .file_replace(other)
            .await
            .unwrap()
            .preview_id
            .expect("preview id");

        let (one, two) = tokio::join!(
            service.file_replace(apply_param(&first)),
            service.file_replace(apply_param(&second)),
        );

        let (winner, content) = match (one, two) {
            (Ok(_), Err(err)) | (Err(err), Ok(_)) => {
                assert!(err.to_string().contains("a.js"), "round {round}: {err}");
                let ok_first = service.previews().get(&first).is_none();
                (
                    ok_first,
                    if ok_first {
                        "logger.debug('a');\n"
                    } else {
                        "logger.warn('a');\n"
                    },
                )
            }
            other => panic!("round {round}: expected exactly one Ok, got {other:?}"),
        };
        assert_eq!(
            fs::read_to_string(&a).unwrap(),
            content,
            "round {round}: file must hold the successful preview (first won: {winner})"
        );
    }
}

#[tokio::test]
async fn test_preview_from_rule_replace_applies_via_file_replace() {
    let dir = TempDir::new().unwrap();
    let a = dir.path().join("a.js");
    fs::write(&a, "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let rule =
        "id: r\nlanguage: javascript\nrule:\n  pattern: console.log($A)\nfix: logger.debug($A)\n";
    let result = service
        .rule_replace(RuleReplaceParam {
            rule_config: rule.to_string(),
            path_pattern: Some("**/*.js".to_string()),
            max_results: 100,
            max_file_size: 50 * 1024 * 1024,
            dry_run: true,
            summary_only: false,
            cursor: None,
            preview_id: None,
        })
        .await
        .unwrap();
    let id = result.preview_id.expect("preview id");

    service.file_replace(apply_param(&id)).await.unwrap();

    assert_eq!(fs::read_to_string(&a).unwrap(), "logger.debug('a');\n");
}

#[tokio::test]
async fn test_rule_replace_applies_a_preview_without_a_rule() {
    let dir = TempDir::new().unwrap();
    let a = dir.path().join("a.js");
    fs::write(&a, "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let id = preview_id(&service).await;
    let param: RuleReplaceParam =
        serde_json::from_value(serde_json::json!({ "preview_id": id, "dry_run": false })).unwrap();

    service.rule_replace(param).await.unwrap();

    assert_eq!(fs::read_to_string(&a).unwrap(), "logger.debug('a');\n");
}

#[tokio::test]
async fn test_apply_preserves_crlf_and_non_ascii() {
    let dir = TempDir::new().unwrap();
    let a = dir.path().join("a.js");
    fs::write(&a, "let s = 'é';\r\nconsole.log(s);\r\n").unwrap();
    let service = service_in(&dir);
    let id = preview_id(&service).await;

    service.file_replace(apply_param(&id)).await.unwrap();

    assert_eq!(
        fs::read_to_string(&a).unwrap(),
        "let s = 'é';\r\nlogger.debug(s);\r\n"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn test_failed_write_restores_and_keeps_preview() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new().unwrap();
    let a = dir.path().join("a.js");
    let b = dir.path().join("b.js");
    fs::write(&a, "console.log('a');\n").unwrap();
    fs::write(&b, "console.log('b');\n").unwrap();
    let service = service_in(&dir);
    let id = preview_id(&service).await;
    fs::set_permissions(&b, fs::Permissions::from_mode(0o444)).unwrap();
    if fs::OpenOptions::new().append(true).open(&b).is_ok() {
        // Running as root: read-only does not stop the write, so nothing to test.
        fs::set_permissions(&b, fs::Permissions::from_mode(0o644)).unwrap();
        return;
    }

    let outcome = service.file_replace(apply_param(&id)).await;
    fs::set_permissions(&b, fs::Permissions::from_mode(0o644)).unwrap();

    let err = outcome.unwrap_err().to_string();
    assert!(err.contains("b.js"), "{err}");
    assert_eq!(fs::read_to_string(&a).unwrap(), "console.log('a');\n");
    assert_eq!(fs::read_to_string(&b).unwrap(), "console.log('b');\n");
    assert!(service.previews().get(&id).is_some());
}

async fn route_with_links(
    service: &AstGrepService,
    tool: &str,
    args: serde_json::Value,
    links_supported: bool,
) -> Result<rmcp::model::CallToolResult, rmcp::model::ErrorData> {
    let request = rmcp::model::CallToolRequestParams::new(tool.to_string())
        .with_arguments(args.as_object().unwrap().clone());
    ast_grep_mcp::tool_router::ToolRouter::route_tool_call(service, request, links_supported).await
}

async fn route(
    service: &AstGrepService,
    tool: &str,
    args: serde_json::Value,
) -> Result<rmcp::model::CallToolResult, rmcp::model::ErrorData> {
    route_with_links(service, tool, args, true).await
}

fn link_count(result: &rmcp::model::CallToolResult) -> usize {
    result
        .content
        .iter()
        .filter(|c| c.as_resource_link().is_some())
        .count()
}

fn first_text(result: &rmcp::model::CallToolResult) -> String {
    result.content[0].as_text().unwrap().text.clone()
}

#[tokio::test]
async fn test_dry_run_links_only_when_supported() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.js"), "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let args = serde_json::json!({
        "path_pattern": "**/*.js",
        "pattern": "console.log($A)",
        "replacement": "logger.debug($A)",
        "language": "javascript",
    });

    let with = route_with_links(&service, "file_replace", args.clone(), true)
        .await
        .unwrap();
    let without = route_with_links(&service, "file_replace", args, false)
        .await
        .unwrap();

    assert_eq!(link_count(&with), 1);
    assert!(first_text(&with).contains("read the linked resources"));
    assert_eq!(link_count(&without), 0);
    let text = first_text(&without);
    assert!(!text.contains("linked resources"), "{text}");
    assert!(text.contains("ast-grep://preview/"), "{text}");
    assert!(text.contains("resources/read"), "{text}");
    // The preview is still stored and reported in the JSON block.
    let json = without
        .content
        .iter()
        .filter_map(|c| c.as_text())
        .find(|t| t.text.starts_with('{'))
        .expect("json block");
    assert!(json.text.contains("\"preview_id\""), "{}", json.text);
}

#[tokio::test]
async fn test_handlers_reject_preview_id_with_explicit_dry_run_true() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.js"), "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let id = preview_id(&service).await;

    for tool in ["file_replace", "rule_replace"] {
        let err = route(
            &service,
            tool,
            serde_json::json!({ "preview_id": id, "dry_run": true }),
        )
        .await
        .unwrap_err();
        assert!(
            err.message.contains("omit dry_run"),
            "{tool}: {}",
            err.message
        );
    }
    assert!(service.previews().get(&id).is_some());
}

#[tokio::test]
async fn test_handlers_apply_with_only_preview_id() {
    let dir = TempDir::new().unwrap();
    let a = dir.path().join("a.js");
    fs::write(&a, "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let id = preview_id(&service).await;

    route(
        &service,
        "file_replace",
        serde_json::json!({ "preview_id": id }),
    )
    .await
    .unwrap();

    assert_eq!(fs::read_to_string(&a).unwrap(), "logger.debug('a');\n");
}

#[tokio::test]
async fn test_rule_replace_handler_requires_rule_config_without_preview_id() {
    let service = AstGrepService::new();

    let err = route(&service, "rule_replace", serde_json::json!({}))
        .await
        .unwrap_err();

    assert!(err.message.contains("rule_config"), "{}", err.message);
}

#[tokio::test]
async fn test_preview_paths_are_absolute() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.js"), "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let id = preview_id(&service).await;

    let preview = service.previews().get(&id).unwrap();

    assert!(std::path::Path::new(&preview.files[0].path).is_absolute());
}

#[tokio::test]
async fn test_preview_path_is_absolute_for_a_single_relative_file() {
    // A path_pattern naming one file, relative to the working directory, as a
    // model typically passes it. The dry run writes nothing.
    let service = AstGrepService::with_config(ServiceConfig {
        root_directories: vec![std::env::current_dir().unwrap()],
        ..Default::default()
    });
    let result = service
        .file_replace(FileReplaceParam {
            path_pattern: "tests/fixtures/sample.js".to_string(),
            pattern: "function $NAME($$$P) { $$$B }".to_string(),
            replacement: "const $NAME = ($$$P) => { $$$B }".to_string(),
            language: "javascript".to_string(),
            ..Default::default()
        })
        .await
        .unwrap();

    let id = result.preview_id.expect("preview id");
    let path = service.previews().get(&id).unwrap().files[0].path.clone();

    assert!(std::path::Path::new(&path).is_absolute(), "{path}");
    assert!(path.ends_with("tests/fixtures/sample.js"), "{path}");
}

#[tokio::test]
async fn test_file_replace_handler_requires_fields_without_preview_id() {
    let dir = TempDir::new().unwrap();
    let a = dir.path().join("a.js");
    fs::write(&a, "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let full = serde_json::json!({
        "path_pattern": "**/*.js", "pattern": "console.log($A)",
        "replacement": "logger.debug($A)", "language": "javascript", "dry_run": false,
    });

    for field in ["pattern", "replacement", "language"] {
        let mut args = full.clone();
        args.as_object_mut().unwrap().remove(field);
        let err = route(&service, "file_replace", args).await.unwrap_err();
        assert!(
            err.message.contains(field) && err.message.contains("unless preview_id"),
            "{field}: {}",
            err.message
        );
    }
    let mut args = full.clone();
    args["pattern"] = serde_json::json!("");
    let err = route(&service, "file_replace", args).await.unwrap_err();
    assert!(err.message.contains("pattern"), "{}", err.message);
    assert_eq!(fs::read_to_string(&a).unwrap(), "console.log('a');\n");
}

#[tokio::test]
async fn test_explicit_empty_replacement_deletes_matches() {
    let dir = TempDir::new().unwrap();
    let a = dir.path().join("a.js");
    fs::write(&a, "console.log('a');\n").unwrap();
    let service = service_in(&dir);

    route(
        &service,
        "file_replace",
        serde_json::json!({
            "path_pattern": "**/*.js", "pattern": "console.log($A)",
            "replacement": "", "language": "javascript", "dry_run": false,
        }),
    )
    .await
    .unwrap();

    assert_eq!(fs::read_to_string(&a).unwrap(), ";\n");
}

async fn dry_run_id(service: &AstGrepService) -> String {
    route(
        service,
        "file_replace",
        serde_json::json!({
            "path_pattern": "**/*.js", "pattern": "console.log($A)",
            "replacement": "logger.debug($A)", "language": "javascript", "dry_run": true,
        }),
    )
    .await
    .unwrap();
    service.previews().live_listing().pop().unwrap().0
}

fn resource_text(result: &rmcp::model::ReadResourceResult) -> (String, Option<String>) {
    match &result.contents[0] {
        rmcp::model::ResourceContents::TextResourceContents {
            text, mime_type, ..
        } => (text.clone(), mime_type.clone()),
        other => panic!("expected text contents, got {other:?}"),
    }
}

#[tokio::test]
async fn test_read_file_resource_returns_diff() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.js"), "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let id = dry_run_id(&service).await;

    let uri = ast_grep_mcp::preview::file_uri(&id, 0);
    let result = service.read_preview_resource(&uri).unwrap();
    let (text, mime) = resource_text(&result);
    assert!(text.contains("+logger.debug('a');"), "{text}");
    assert_eq!(mime.as_deref(), Some("text/x-diff"));
}

#[tokio::test]
async fn test_read_index_resource_lists_files() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.js"), "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let id = dry_run_id(&service).await;

    let result = service
        .read_preview_resource(&ast_grep_mcp::preview::preview_uri(&id))
        .unwrap();
    let (text, mime) = resource_text(&result);
    let file_uri = ast_grep_mcp::preview::file_uri(&id, 0);
    assert!(text.contains("a.js") && text.contains(&file_uri), "{text}");
    assert!(text.starts_with("0. "), "{text}");
    assert!(text.contains("(1 changes)"), "{text}");
    assert_eq!(mime.as_deref(), Some("text/plain"));
}

#[tokio::test]
async fn test_read_unknown_preview_says_expired() {
    let dir = TempDir::new().unwrap();
    let service = service_in(&dir);
    let err = service
        .read_preview_resource("ast-grep://preview/deadbeef/0")
        .unwrap_err();
    assert!(
        err.message.contains("expired or never existed"),
        "{}",
        err.message
    );
}

#[tokio::test]
async fn test_read_malformed_uri_and_bad_file_index_are_not_found() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.js"), "console.log('a');\n").unwrap();
    let service = service_in(&dir);
    let id = dry_run_id(&service).await;

    let err = service
        .read_preview_resource("http://example.com/x")
        .unwrap_err();
    assert_eq!(err.message, "Unknown resource http://example.com/x");
    let err = service
        .read_preview_resource(&ast_grep_mcp::preview::file_uri(&id, 5))
        .unwrap_err();
    assert_eq!(err.message, format!("Preview {id} has no file 5"));
}

const RULE: &str =
    "id: r\nlanguage: javascript\nrule:\n  pattern: console.log($A)\nfix: logger.debug($A)\n";

fn rule_param(cursor: Option<CursorParam>) -> RuleReplaceParam {
    RuleReplaceParam {
        rule_config: RULE.to_string(),
        path_pattern: Some("**/*.js".to_string()),
        max_results: 100,
        max_file_size: 50 * 1024 * 1024,
        dry_run: true,
        summary_only: false,
        cursor,
        preview_id: None,
    }
}

#[tokio::test]
async fn test_rule_replace_page_stops_at_size_budget_and_resumes() {
    let dir = TempDir::new().unwrap();
    for name in ["a.js", "b.js", "c.js"] {
        write_js(&dir, name, PAGE_BYTE_BUDGET / 4 + 1024);
    }
    let service = service_in(&dir);

    let first = service.rule_replace(rule_param(None)).await.unwrap();
    assert!(first.stopped_at_size_limit);
    let cursor = first.next_cursor.clone().unwrap();
    assert!(!cursor.is_complete);
    assert!(cursor.last_file_path.ends_with("a.js"));

    let mut seen = HashSet::new();
    let mut result = first;
    for _ in 0..5 {
        let id = result.preview_id.clone().expect("preview id");
        for file in service.previews().get(&id).unwrap().files {
            assert!(seen.insert(file.path), "file previewed twice");
        }
        let cursor = result.next_cursor.clone().unwrap();
        if cursor.is_complete {
            break;
        }
        result = service
            .rule_replace(rule_param(Some(CursorParam {
                last_file_path: cursor.last_file_path,
                is_complete: false,
            })))
            .await
            .unwrap();
    }
    assert_eq!(seen.len(), 3, "every file lands in exactly one preview");
}

#[tokio::test]
async fn test_rule_replace_all_skipped_page_has_no_preview() {
    let dir = TempDir::new().unwrap();
    write_js(&dir, "a.js", PAGE_BYTE_BUDGET / 2 + 1024);
    let service = service_in(&dir);

    let result = service.rule_replace(rule_param(None)).await.unwrap();

    assert!(result.preview_id.is_none());
    assert_eq!(result.skipped_files.len(), 1);
    assert!(result.skipped_files[0].file_path.ends_with("a.js"));
    assert!(service.previews().live().is_empty());
}
