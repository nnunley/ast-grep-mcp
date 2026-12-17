use super::engine::{Rule, check_rule};
use super::types::{
    CreateRuleParam, CreateRuleResult, DeleteRuleParam, DeleteRuleResult, GetRuleParam,
    GetRuleResult, ListRulesParam, ListRulesResult, RuleInfo,
};
use crate::errors::ServiceError;
use ast_grep_config::SerializableRuleConfig;
use ast_grep_language::SupportLang;
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Clone)]
pub struct RuleStorage {
    rule_directories: Vec<PathBuf>,
}

impl RuleStorage {
    pub fn new(rules_directory: PathBuf) -> Self {
        Self {
            rule_directories: vec![rules_directory],
        }
    }

    pub fn with_directories(directories: Vec<PathBuf>) -> Self {
        Self {
            rule_directories: directories,
        }
    }

    pub async fn create_rule(
        &self,
        param: CreateRuleParam,
    ) -> Result<CreateRuleResult, ServiceError> {
        // Check the rule as ast-grep does, before anything is written
        let rule = check_rule(&param.rule_config)?;

        // Use the first directory for creating new rules
        let primary_dir = self
            .rule_directories
            .first()
            .ok_or_else(|| ServiceError::Internal("No rule directories configured".to_string()))?;

        // Check the id before creating anything on disk
        let file_path = rule_file_path(primary_dir, &rule.id)?;

        // Ensure rules directory exists
        fs::create_dir_all(primary_dir)?;

        // Check if file already exists
        let is_update = file_path.exists();

        if is_update && !param.overwrite {
            return Err(ServiceError::Internal(format!(
                "Rule '{}' already exists. Use overwrite=true to replace it.",
                rule.id
            )));
        }

        // Write the rule to file
        fs::write(&file_path, &param.rule_config)?;

        Ok(CreateRuleResult {
            rule_id: rule.id.clone(),
            created: !is_update, // false if updating existing rule
            file_path: file_path.to_string_lossy().to_string(),
        })
    }

    pub async fn list_rules(&self, param: ListRulesParam) -> Result<ListRulesResult, ServiceError> {
        let mut rules = Vec::new();
        let mut seen_rule_ids = std::collections::HashMap::new();

        // Search in all rule directories
        for directory in &self.rule_directories {
            if !directory.exists() {
                continue;
            }

            // Read all .yaml files in the rules directory
            for entry in fs::read_dir(directory)? {
                let entry = entry?;
                let path = entry.path();

                if path.extension().and_then(|s| s.to_str()) == Some("yaml")
                    || path.extension().and_then(|s| s.to_str()) == Some("yml")
                {
                    match self.load_rule_from_file(&path) {
                        Ok(rule) => {
                            let language = enum_name(&rule.language).to_lowercase();
                            let severity = enum_name(&rule.severity);
                            // Apply filters
                            let mut include = true;

                            if let Some(ref lang) = param.language
                                && language != lang.to_lowercase()
                            {
                                include = false;
                            }

                            if let Some(ref wanted) = param.severity
                                && severity != *wanted
                            {
                                include = false;
                            }

                            // NOTE: We currently deduplicate rules by ID (first wins)
                            // This differs from ast-grep CLI which loads ALL rules including duplicates
                            if include {
                                if let Some(first_path) = seen_rule_ids.get(&rule.id) {
                                    // Emit warning for duplicate rule ID
                                    eprintln!(
                                        "Warning: Duplicate rule ID '{}' found in:\n  \
                                     - Current: {}\n  \
                                     - First loaded from: {}\n  \
                                     The rule from the current file will be ignored.",
                                        rule.id,
                                        path.display(),
                                        first_path
                                    );
                                } else {
                                    seen_rule_ids.insert(
                                        rule.id.clone(),
                                        path.to_string_lossy().to_string(),
                                    );
                                    rules.push(RuleInfo {
                                        id: rule.id.clone(),
                                        message: Some(rule.message.clone())
                                            .filter(|message| !message.is_empty()),
                                        language,
                                        severity: Some(severity),
                                        file_path: path.to_string_lossy().to_string(),
                                        has_fix: !rule.fixer.is_empty(),
                                        error: None,
                                    });
                                }
                            }
                        }
                        Err(error) => {
                            // A broken file has no known language or severity, so any filter
                            // excludes it; unfiltered, it is listed with the reason.
                            if param.language.is_none() && param.severity.is_none() {
                                rules.push(RuleInfo {
                                    id: path
                                        .file_stem()
                                        .map(|stem| stem.to_string_lossy().to_string())
                                        .unwrap_or_default(),
                                    message: None,
                                    language: "unknown".to_string(),
                                    severity: None,
                                    file_path: path.to_string_lossy().to_string(),
                                    has_fix: false,
                                    error: Some(error.to_string()),
                                });
                            }
                        }
                    }
                }
            }
        }

        Ok(ListRulesResult { rules })
    }

    pub async fn get_rule(&self, param: GetRuleParam) -> Result<GetRuleResult, ServiceError> {
        // Search for the rule in all directories
        for directory in &self.rule_directories {
            let file_path = rule_file_path(directory, &param.rule_id)?;

            if file_path.exists() {
                let content = fs::read_to_string(&file_path)?;
                let file_path = file_path.to_string_lossy().to_string();
                let parsed = check_rule(&content).and_then(|_| {
                    // `Rule` keeps its parsed form private; read the YAML back as the
                    // serializable config ast-grep builds it from.
                    let config =
                        ast_grep_config::from_str::<SerializableRuleConfig<SupportLang>>(&content)
                            .map_err(|error| ServiceError::ParserError(error.to_string()))?;
                    serde_json::to_value(config)
                        .map_err(|error| ServiceError::ParserError(error.to_string()))
                });
                return Ok(match parsed {
                    Ok(rule_config) => GetRuleResult {
                        rule_config,
                        file_path,
                        error: None,
                    },
                    Err(error) => GetRuleResult {
                        rule_config: serde_json::Value::String(content),
                        file_path,
                        error: Some(error.to_string()),
                    },
                });
            }
        }

        // Rule not found in any directory
        Err(ServiceError::Internal(format!(
            "Rule '{}' not found",
            param.rule_id
        )))
    }

    pub async fn delete_rule(
        &self,
        param: DeleteRuleParam,
    ) -> Result<DeleteRuleResult, ServiceError> {
        // Search for the rule in all directories
        for directory in &self.rule_directories {
            let file_path = rule_file_path(directory, &param.rule_id)?;

            if file_path.exists() {
                fs::remove_file(&file_path)?;
                return Ok(DeleteRuleResult {
                    rule_id: param.rule_id,
                    deleted: true,
                    message: "Rule deleted successfully".to_string(),
                });
            }
        }

        Ok(DeleteRuleResult {
            rule_id: param.rule_id,
            deleted: false,
            message: "Rule not found".to_string(),
        })
    }

    fn load_rule_from_file(&self, path: &PathBuf) -> Result<Rule, ServiceError> {
        let content = fs::read_to_string(path)?;
        check_rule(&content)
    }
}

/// The file a rule id is stored in: `<directory>/<id>.yaml`.
///
/// The id must be a single file name. Path separators, `.`, `..` and absolute
/// paths are rejected, so an id can never reach outside the rules directory.
fn rule_file_path(directory: &Path, id: &str) -> Result<PathBuf, ServiceError> {
    let mut components = Path::new(id).components();
    let single_name = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    );
    if !single_name || id.contains(['/', '\\']) {
        return Err(ServiceError::ParserError(format!(
            "Rule id '{id}' can't be used as a file name. Use an id without path separators, and not '.' or '..'."
        )));
    }
    Ok(directory.join(format!("{id}.yaml")))
}

/// A serde-renamed enum's string form, e.g. `warning` for a severity, `javascript` for a
/// language; what the YAML spells and what the list filters compare against.
fn enum_name<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        _ => String::new(),
    }
}
