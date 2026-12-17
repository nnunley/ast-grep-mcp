//! Rule storage and listing run on ast-grep's own rule parser.

use ast_grep_mcp::ast_grep_service::AstGrepService;
use ast_grep_mcp::config::ServiceConfig;
use ast_grep_mcp::rules::RuleStorage;
use ast_grep_mcp::rules::types::{CreateRuleParam, DeleteRuleParam, GetRuleParam, ListRulesParam};
use ast_grep_mcp::{RuleSearchParam, RuleValidateParam};
use std::fs;
use tempfile::TempDir;

const GOOD: &str = "id: good\nlanguage: javascript\nseverity: warning\nrule:\n  pattern: console.log($A)\nfix: logger.log($A)\n";

/// A rules folder one level inside a temp folder, so `../name` points at a file
/// the tests can plant and inspect outside the rules folder.
fn nested_storage() -> (TempDir, std::path::PathBuf, RuleStorage) {
    let root = TempDir::new().unwrap();
    let rules = root.path().join("rules");
    fs::create_dir_all(&rules).unwrap();
    let storage = RuleStorage::new(rules.clone());
    (root, rules, storage)
}

#[tokio::test]
async fn test_create_rule_rejects_id_that_escapes_rules_folder() {
    let (root, _rules, storage) = nested_storage();
    let yaml = "id: ../escape\nlanguage: javascript\nrule:\n  pattern: foo($A)\n";
    let error = storage
        .create_rule(CreateRuleParam {
            rule_config: yaml.to_string(),
            overwrite: false,
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("../escape"), "got: {error}");
    assert!(!root.path().join("escape.yaml").exists());
}

#[tokio::test]
async fn test_create_rule_rejects_absolute_id() {
    let (root, _rules, storage) = nested_storage();
    let target = root.path().join("abs");
    let yaml = format!(
        "id: '{}'\nlanguage: javascript\nrule:\n  pattern: foo($A)\n",
        target.display()
    );
    assert!(
        storage
            .create_rule(CreateRuleParam {
                rule_config: yaml,
                overwrite: false,
            })
            .await
            .is_err()
    );
    assert!(!root.path().join("abs.yaml").exists());
}

#[tokio::test]
async fn test_get_rule_rejects_id_that_escapes_rules_folder() {
    let (root, _rules, storage) = nested_storage();
    fs::write(root.path().join("outside.yaml"), GOOD).unwrap();
    let result = storage
        .get_rule(GetRuleParam {
            rule_id: "../outside".to_string(),
        })
        .await;
    assert!(result.is_err(), "read a file outside the rules folder");
}

#[tokio::test]
async fn test_delete_rule_rejects_id_that_escapes_rules_folder() {
    let (root, _rules, storage) = nested_storage();
    let outside = root.path().join("outside.yaml");
    fs::write(&outside, GOOD).unwrap();
    let result = storage
        .delete_rule(DeleteRuleParam {
            rule_id: "../outside".to_string(),
        })
        .await;
    assert!(result.is_err());
    assert!(outside.exists(), "deleted a file outside the rules folder");
}

#[tokio::test]
async fn test_create_rule_rejects_every_non_file_name_id() {
    let (_root, _rules, storage) = nested_storage();
    for id in [".", "..", "a/b", "a\\b", "''"] {
        let yaml = format!("id: {id}\nlanguage: javascript\nrule:\n  pattern: foo($A)\n");
        let result = storage
            .create_rule(CreateRuleParam {
                rule_config: yaml,
                overwrite: false,
            })
            .await;
        assert!(result.is_err(), "accepted id {id}");
    }
}

#[tokio::test]
async fn test_create_rule_with_bad_id_creates_no_rules_folder() {
    let root = TempDir::new().unwrap();
    let rules = root.path().join("rules");
    let storage = RuleStorage::new(rules.clone());
    let yaml = "id: ../escape\nlanguage: javascript\nrule:\n  pattern: foo($A)\n";
    let result = storage
        .create_rule(CreateRuleParam {
            rule_config: yaml.to_string(),
            overwrite: false,
        })
        .await;
    assert!(result.is_err());
    assert!(
        !rules.exists(),
        "created the rules folder for a rejected id"
    );
}

#[tokio::test]
async fn test_create_rule_accepts_ordinary_id_with_dots() {
    let (_root, rules, storage) = nested_storage();
    let yaml = "id: no-console.v2\nlanguage: javascript\nrule:\n  pattern: foo($A)\n";
    storage
        .create_rule(CreateRuleParam {
            rule_config: yaml.to_string(),
            overwrite: false,
        })
        .await
        .unwrap();
    assert!(rules.join("no-console.v2.yaml").exists());
}

#[tokio::test]
async fn test_create_rule_rejects_invalid_with_ast_grep_message() {
    let dir = TempDir::new().unwrap();
    let storage = RuleStorage::new(dir.path().to_path_buf());
    let yaml = "id: bad\nlanguage: javascript\nrule:\n  pattern: foo($A)\nbogus: 1\n";
    let error = storage
        .create_rule(CreateRuleParam {
            rule_config: yaml.to_string(),
            overwrite: false,
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("bogus"), "got: {error}");
    assert!(!dir.path().join("bad.yaml").exists());
}

#[tokio::test]
async fn test_list_rules_reports_broken_file_and_lists_others() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("good.yaml"), GOOD).unwrap();
    fs::write(dir.path().join("broken.yaml"), "id: broken\nbogus: 1\n").unwrap();
    let storage = RuleStorage::new(dir.path().to_path_buf());

    let all = storage
        .list_rules(ListRulesParam {
            language: None,
            severity: None,
        })
        .await
        .unwrap();
    assert_eq!(all.rules.len(), 2);
    let good = all.rules.iter().find(|r| r.id == "good").unwrap();
    assert_eq!(good.language, "javascript");
    assert_eq!(good.severity.as_deref(), Some("warning"));
    assert!(good.has_fix);
    assert!(good.error.is_none());
    let broken = all.rules.iter().find(|r| r.id == "broken").unwrap();
    assert_eq!(broken.language, "unknown");
    assert!(broken.error.is_some());

    let filtered = storage
        .list_rules(ListRulesParam {
            language: Some("javascript".to_string()),
            severity: Some("warning".to_string()),
        })
        .await
        .unwrap();
    assert_eq!(filtered.rules.len(), 1);
    assert_eq!(filtered.rules[0].id, "good");
}

#[tokio::test]
async fn test_get_rule_returns_parsed_rule_and_error_for_broken_file() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("good.yaml"), GOOD).unwrap();
    fs::write(dir.path().join("broken.yaml"), "id: broken\nbogus: 1\n").unwrap();
    let storage = RuleStorage::new(dir.path().to_path_buf());

    let good = storage
        .get_rule(GetRuleParam {
            rule_id: "good".to_string(),
        })
        .await
        .unwrap();
    assert_eq!(good.rule_config["id"], "good");
    assert_eq!(good.rule_config["language"], "JavaScript"); // ast-grep's own spelling
    assert!(good.error.is_none());

    let broken = storage
        .get_rule(GetRuleParam {
            rule_id: "broken".to_string(),
        })
        .await
        .unwrap();
    assert_eq!(broken.rule_config, "id: broken\nbogus: 1\n");
    assert!(broken.error.is_some());
}

#[tokio::test]
async fn test_validate_rule_rejects_bad_files_glob() {
    let yaml = "id: g\nlanguage: javascript\nfiles:\n  - 'src/['\nrule:\n  pattern: foo($A)\n";
    let result = AstGrepService::new()
        .validate_rule(RuleValidateParam {
            rule_config: yaml.to_string(),
            test_code: None,
        })
        .await
        .unwrap();
    assert!(!result.valid);
    assert!(
        result.errors[0].contains("files"),
        "got: {:?}",
        result.errors
    );
}

#[tokio::test]
async fn test_rule_search_severity_off_is_an_error() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("a.js"), "console.log(1);").unwrap();
    let service = AstGrepService::with_config(ServiceConfig {
        root_directories: vec![dir.path().to_path_buf()],
        ..Default::default()
    });
    let yaml = "id: off\nlanguage: javascript\nseverity: off\nrule:\n  pattern: console.log($A)\n";
    let error = service
        .rule_search(RuleSearchParam {
            rule_config: yaml.to_string(),
            path_pattern: None,
            max_results: 100,
            max_file_size: 1_000_000,
            cursor: None,
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(
        error.contains(
            "The rule has severity: off, so it runs on no file. Remove severity or set it to hint, info, warning or error."
        ),
        "got: {error}"
    );
}
