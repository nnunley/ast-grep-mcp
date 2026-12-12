use super::ast::Rule;
use super::engine::parse_rule;
use super::evaluation::RuleEvaluator;
use super::types::{RuleConfig, RuleTestResult, RuleValidateParam, RuleValidateResult};
use crate::errors::ServiceError;
use serde::{Deserialize, Serialize};

/// Rule configuration that supports direct parsing into Rule enum
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleConfigEnum {
    pub id: String,
    pub message: Option<String>,
    pub language: String,
    pub severity: Option<String>,
    pub rule: Rule,
    pub fix: Option<String>,
}

/// Parse rule configuration with enum-based Rule AST
pub fn parse_rule_config_enum(content: &str) -> Result<RuleConfigEnum, ServiceError> {
    // Try parsing as YAML first
    if let Ok(rule) = serde_yaml::from_str::<RuleConfigEnum>(content) {
        return Ok(rule);
    }

    // Fall back to JSON
    if let Ok(rule) = serde_json::from_str::<RuleConfigEnum>(content) {
        return Ok(rule);
    }

    Err(ServiceError::ParserError(
        "The rule must be valid YAML or JSON".to_string(),
    ))
}

pub fn parse_rule_config(content: &str) -> Result<RuleConfig, ServiceError> {
    // Try parsing as YAML first
    if let Ok(rule) = serde_yaml::from_str::<RuleConfig>(content) {
        return Ok(rule);
    }

    // Fall back to JSON
    if let Ok(rule) = serde_json::from_str::<RuleConfig>(content) {
        return Ok(rule);
    }

    Err(ServiceError::ParserError(
        "The rule must be valid YAML or JSON".to_string(),
    ))
}

/// The errors ast-grep reports for a rule: empty when it parses.
pub fn validate_rule_config(content: &str) -> Vec<String> {
    match parse_rule(content) {
        Ok(_) => vec![],
        Err(error) => vec![error.to_string()],
    }
}

/// Check a rule as ast-grep does and, given `test_code`, run the whole rule on it.
pub async fn validate_rule(param: RuleValidateParam) -> Result<RuleValidateResult, ServiceError> {
    let rule = match parse_rule(&param.rule_config) {
        Ok(rule) => rule,
        Err(error) => {
            return Ok(RuleValidateResult {
                valid: false,
                errors: vec![error.to_string()],
                test_results: None,
            });
        }
    };
    let test_results = param.test_code.as_deref().map(|code| {
        let matches = RuleEvaluator::new().find_matches(&rule, code);
        RuleTestResult {
            matches_found: matches.len(),
            sample_matches: matches.into_iter().take(5).map(|m| m.text).collect(),
        }
    });
    Ok(RuleValidateResult {
        valid: true,
        errors: vec![],
        test_results,
    })
}
