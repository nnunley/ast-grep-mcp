use super::engine::{RuleEvaluator, check_rule};
use super::types::{RuleTestResult, RuleValidateParam, RuleValidateResult};
use crate::errors::ServiceError;

/// The errors ast-grep reports for a rule: empty when it parses.
pub fn validate_rule_config(content: &str) -> Vec<String> {
    match check_rule(content) {
        Ok(_) => vec![],
        Err(error) => vec![error.to_string()],
    }
}

/// Check a rule as ast-grep does and, given `test_code`, run the whole rule on it.
pub async fn validate_rule(param: RuleValidateParam) -> Result<RuleValidateResult, ServiceError> {
    let rule = match check_rule(&param.rule_config) {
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
