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
