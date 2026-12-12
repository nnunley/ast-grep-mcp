//! Rule engine backed by `ast-grep-config`.
//!
//! Parses a rule's YAML with ast-grep's own parser and runs it with ast-grep's own
//! matcher and fixer, so every rule key ast-grep supports behaves as it does in the CLI.

use crate::errors::ServiceError;
use crate::types::{ChangeResult, MatchResult};
use ast_grep_config::{GlobalRules, RuleCollection, RuleConfig, Severity, from_yaml_string};
use ast_grep_core::meta_var::MetaVariable;
use ast_grep_core::tree_sitter::LanguageExt;
use ast_grep_language::SupportLang;
use std::collections::HashMap;
use std::error::Error;

/// A parsed ast-grep rule.
pub type Rule = RuleConfig<SupportLang>;

/// The result of applying a rule's fixer to a source string.
#[derive(Debug, Clone)]
pub struct Rewrite {
    /// The source after every edit is applied.
    pub new_code: String,
    /// One entry per edit written, in source order.
    pub changes: Vec<ChangeResult>,
}

/// Parse YAML holding exactly one rule.
pub fn parse_rule(yaml: &str) -> Result<Rule, ServiceError> {
    let mut rules = from_yaml_string::<SupportLang>(yaml, &GlobalRules::default())
        .map_err(|error| ServiceError::ParserError(error_chain(&error)))?;
    match rules.len() {
        0 => Err(ServiceError::ParserError(
            "rule_config holds no rule".to_string(),
        )),
        1 => Ok(rules.remove(0)),
        n => Err(ServiceError::ParserError(format!(
            "holds {n} rules; a rule file or rule_config must hold one"
        ))),
    }
}

/// Wrap a rule in ast-grep's `RuleCollection`, which selects the files a rule runs on as the
/// CLI does: by language from the file extension, then the rule's `files`/`ignores` globs.
/// As in `ast-grep scan`, a rule with `severity: off` runs on no file.
pub fn rule_collection(rule: Rule) -> Result<RuleCollection<SupportLang>, ServiceError> {
    RuleCollection::try_new(vec![rule]).map_err(|error| {
        ServiceError::ParserError(format!("Invalid glob in `files` or `ignores`: {error}"))
    })
}

/// Parse a rule and check everything ast-grep checks before running it, including that its
/// `files`/`ignores` globs compile. Used wherever a rule is accepted: validate, create, search
/// and replace.
pub fn check_rule(yaml: &str) -> Result<Rule, ServiceError> {
    // `RuleCollection` consumes the rule and `Rule` is not `Clone`, so parse a second copy to return.
    rule_collection(parse_rule(yaml)?)?;
    parse_rule(yaml)
}

/// The collection a search or replace runs: `rule_collection`, but a rule with `severity: off`
/// is an error here, since ast-grep would silently run it on no file.
pub fn runnable_collection(rule: Rule) -> Result<RuleCollection<SupportLang>, ServiceError> {
    if rule.severity == Severity::Off {
        return Err(ServiceError::ParserError(
            "The rule has severity: off, so it runs on no file. Remove severity or set it to hint, info, warning or error."
                .to_string(),
        ));
    }
    rule_collection(rule)
}

/// An error's `Display` text followed by its `source()` chain, so the offending key is named.
fn error_chain(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !text.contains(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
    }
    text
}

/// Runs parsed rules against source code.
#[derive(Debug, Clone, Default)]
pub struct RuleEvaluator;

impl RuleEvaluator {
    pub fn new() -> Self {
        Self
    }

    /// Every match of `rule` in `code`. Positions are 0-based; columns count characters.
    pub fn find_matches(&self, rule: &Rule, code: &str) -> Vec<MatchResult> {
        let root = rule.language.ast_grep(code);
        root.root()
            .find_all(&rule.matcher)
            .map(|node_match| {
                let mut result = MatchResult::from_node_match(&node_match);
                result.vars = captured_vars(&node_match, code);
                result
            })
            .collect()
    }

    /// Apply the rule's first fixer with ast-grep's own replacement (non-overlapping edits,
    /// outer match wins). `None` when nothing matches or the rule has no fixer.
    pub fn rewrite(&self, rule: &Rule, code: &str) -> Result<Option<Rewrite>, ServiceError> {
        let Some(fixer) = rule.fixer.first() else {
            return Ok(None);
        };
        let root = rule.language.ast_grep(code);
        // Not `replace_all`: it takes the replacer by value, and the blanket `Replacer` impl
        // for `&Fixer` drops the fixer's `expandStart`/`expandEnd` range. Matches come in
        // source order, outer before inner; an edit overlapping an earlier one is skipped.
        let mut edits = Vec::new();
        let mut written_to = 0;
        for node_match in root.root().find_all(&rule.matcher) {
            let edit = node_match.make_edit(&rule.matcher, fixer);
            if edit.position >= written_to {
                written_to = edit.position + edit.deleted_length;
                edits.push(edit);
            }
        }
        if edits.is_empty() {
            return Ok(None);
        }

        let line_starts: Vec<usize> = std::iter::once(0)
            .chain(code.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let position = |offset: usize| {
            let line = line_starts.partition_point(|&start| start <= offset) - 1;
            (line, code[line_starts[line]..offset].chars().count())
        };

        let mut new_code = code.to_string();
        let mut changes = Vec::with_capacity(edits.len());
        for edit in &edits {
            let start = edit.position;
            let end = start + edit.deleted_length;
            let new_text = String::from_utf8(edit.inserted_text.clone()).map_err(|error| {
                ServiceError::ParserError(format!("Replacement is not valid UTF-8: {error}"))
            })?;
            let (start_line, start_col) = position(start);
            let (end_line, end_col) = position(end);
            changes.push(ChangeResult {
                start_line,
                end_line,
                start_col,
                end_col,
                old_text: code[start..end].to_string(),
                new_text,
            });
        }
        // Edits are sorted and non-overlapping; apply back to front to keep offsets valid.
        for change_edit in edits.iter().rev() {
            let start = change_edit.position;
            let end = start + change_edit.deleted_length;
            let inserted = String::from_utf8_lossy(&change_edit.inserted_text);
            new_code.replace_range(start..end, &inserted);
        }
        Ok(Some(Rewrite { new_code, changes }))
    }
}

/// Captured variables: single captures and transformed values as their text, `$$$` captures as
/// the source spanning the first to last captured node (empty for none).
fn captured_vars(
    node_match: &ast_grep_core::NodeMatch<'_, ast_grep_core::tree_sitter::StrDoc<SupportLang>>,
    code: &str,
) -> HashMap<String, String> {
    let env = node_match.get_env();
    let mut vars = HashMap::new();
    for variable in env.get_matched_variables() {
        match variable {
            MetaVariable::Capture(name, _) => {
                let text = match env.get_match(&name) {
                    Some(node) => node.text().to_string(),
                    None => match env.get_transformed(&name) {
                        Some(bytes) => String::from_utf8_lossy(bytes).into_owned(),
                        None => continue,
                    },
                };
                vars.insert(name, text);
            }
            MetaVariable::MultiCapture(name) => {
                let nodes = env.get_multiple_matches(&name);
                let text = match (nodes.first(), nodes.last()) {
                    (Some(first), Some(last)) => {
                        code[first.range().start..last.range().end].to_string()
                    }
                    _ => String::new(),
                };
                vars.insert(name, text);
            }
            MetaVariable::Dropped(_) | MetaVariable::Multiple => {}
        }
    }
    vars
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(body: &str) -> Rule {
        parse_rule(&format!("id: t\nlanguage: javascript\nrule:\n{body}")).unwrap()
    }

    fn indent(body: &str) -> String {
        body.lines().map(|l| format!("  {l}\n")).collect::<String>()
    }

    fn full(rule_body: &str, extra: &str) -> Rule {
        parse_rule(&format!(
            "id: t\nlanguage: javascript\nrule:\n{}{extra}",
            indent(rule_body)
        ))
        .unwrap()
    }

    #[test]
    fn test_constraints_filter_matches() {
        let r = full(
            "pattern: console.log($A)",
            "constraints:\n  A:\n    kind: string\n",
        );
        let m = RuleEvaluator::new().find_matches(&r, "console.log('a'); console.log(b);");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].text, "console.log('a')");
    }

    #[test]
    fn test_relational_key_beside_pattern() {
        let r = full(
            "pattern: return $X\ninside:\n  kind: arrow_function\n  stopBy: end",
            "",
        );
        let m = RuleEvaluator::new()
            .find_matches(&r, "function f(){ return 1 } const g = () => { return 2 }");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].text, "return 2");
    }

    #[test]
    fn test_fix_accepts_ellipsis_and_keeps_semicolon() {
        let r = full(
            "pattern: console.log($$$ARGS)",
            "fix: logger.debug($$$ARGS)\n",
        );
        let ev = RuleEvaluator::new();
        let m = ev.find_matches(&r, "console.log(a, b);\n");
        assert_eq!(m[0].vars["ARGS"], "a, b");
        let rw = ev.rewrite(&r, "console.log(a, b);\n").unwrap().unwrap();
        assert_eq!(rw.new_code, "logger.debug(a, b);\n");
        assert_eq!(rw.changes.len(), 1);
    }

    #[test]
    fn test_transform_feeds_fix() {
        let r = full(
            "pattern: foo($A)",
            "transform:\n  B:\n    substring:\n      source: $A\n      startChar: 1\n      endChar: -1\nfix: bar($B)\n",
        );
        let rw = RuleEvaluator::new()
            .rewrite(&r, "foo('xy');")
            .unwrap()
            .unwrap();
        assert_eq!(rw.new_code, "bar(xy);");
    }

    #[test]
    fn test_overlap_writes_outer_edit_only() {
        let r = full("pattern: f($A)", "fix: g($A)\n");
        let rw = RuleEvaluator::new()
            .rewrite(&r, "f(f(1));")
            .unwrap()
            .unwrap();
        assert_eq!(rw.changes.len(), 1);
        assert_eq!(rw.new_code, "g(f(1));");
    }

    #[test]
    fn test_rewrite_none_without_fixer_or_match() {
        let ev = RuleEvaluator::new();
        let no_fix = full("pattern: f($A)", "");
        assert!(ev.rewrite(&no_fix, "f(1)").unwrap().is_none());
        let fix = full("pattern: f($A)", "fix: g($A)\n");
        assert!(ev.rewrite(&fix, "h(1)").unwrap().is_none());
    }

    #[test]
    fn test_invalid_rule_names_key() {
        let err = parse_rule("id: t\nlanguage: javascript\nrule:\n  patern: foo($A)\n")
            .err()
            .unwrap();
        match err {
            ServiceError::ParserError(text) => assert!(text.contains("patern"), "{text}"),
            other => panic!("expected ParserError, got {other:?}"),
        }
    }

    #[test]
    fn test_constraint_on_unknown_variable_is_an_error() {
        let result = parse_rule(
            "id: t\nlanguage: javascript\nrule:\n  pattern: console.log($A)\nconstraints:\n  Z:\n    kind: string\n",
        );
        let err = result.err().unwrap();
        match err {
            ServiceError::ParserError(text) => assert!(text.contains("`Z`"), "{text}"),
            other => panic!("expected ParserError, got {other:?}"),
        }
    }

    #[test]
    fn test_rewrite_positions_count_characters() {
        let r = full("pattern: foo($A)", "fix: bar($A)\n");
        let rw = RuleEvaluator::new()
            .rewrite(&r, "const s = 'é'; foo(1);")
            .unwrap()
            .unwrap();
        let c = &rw.changes[0];
        assert_eq!((c.start_line, c.end_line), (0, 0));
        assert_eq!((c.start_col, c.end_col), (15, 21));
        assert_eq!(c.old_text, "foo(1)");
        assert_eq!(c.new_text, "bar(1)");
    }

    #[test]
    fn test_rewrite_positions_span_lines() {
        let r = full("pattern: foo($$$A)", "fix: bar($$$A)\n");
        let rw = RuleEvaluator::new()
            .rewrite(&r, "x;\nfoo(1,\n  2);\n")
            .unwrap()
            .unwrap();
        let c = &rw.changes[0];
        assert_eq!((c.start_line, c.end_line), (1, 2));
        assert_eq!((c.start_col, c.end_col), (0, 4));
    }

    #[test]
    fn test_fix_expand_end_widens_edit() {
        let r = full(
            "pattern: foo($A)",
            "fix:\n  template: ''\n  expandEnd:\n    regex: ','\n",
        );
        let rw = RuleEvaluator::new()
            .rewrite(&r, "const xs = [foo(1), bar(2), foo(3)];\n")
            .unwrap()
            .unwrap();
        assert_eq!(rw.new_code, "const xs = [ bar(2), ];\n");
        assert_eq!(rw.changes[0].old_text, "foo(1),");
    }

    #[test]
    fn test_expanded_edit_swallows_later_match() {
        // As `ast-grep scan -U`: the first edit widens over f(2), so f(2)'s own edit is dropped.
        let r = full(
            "pattern: f($A)",
            "fix:\n  template: X\n  expandEnd:\n    stopBy: end\n    regex: '2'\n",
        );
        let rw = RuleEvaluator::new()
            .rewrite(&r, "f(1), f(2);\n")
            .unwrap()
            .unwrap();
        assert_eq!(rw.new_code, "X;\n");
        assert_eq!(rw.changes.len(), 1);
    }

    #[test]
    fn test_empty_ellipsis_capture_is_empty_string() {
        let r = rule("  pattern: foo($$$ARGS)");
        let m = RuleEvaluator::new().find_matches(&r, "foo();");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].vars.get("ARGS").map(String::as_str), Some(""));
    }

    #[test]
    fn test_multiple_rules_rejected() {
        let one = "id: t\nlanguage: javascript\nrule:\n  pattern: foo($A)\n";
        let err = parse_rule(&format!("{one}---\n{one}")).err().unwrap();
        assert!(
            matches!(&err, ServiceError::ParserError(m) if m == "holds 2 rules; a rule file or rule_config must hold one")
        );
    }

    #[test]
    fn test_empty_documents_ignored() {
        let one = "id: t\nlanguage: javascript\nrule:\n  pattern: foo($A)\n";
        assert!(parse_rule(&format!("---\n{one}---\n")).is_ok());
        let err = parse_rule("---\n---\n").err().unwrap();
        assert!(matches!(&err, ServiceError::ParserError(m) if m == "rule_config holds no rule"));
    }

    #[test]
    fn test_positions_with_non_ascii_prefix() {
        let r = rule("  pattern: console.log($A)");
        let m = RuleEvaluator::new().find_matches(&r, "const s = 'é'; console.log(s);");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].start_line, 0);
        assert_eq!(m[0].start_col, 15);
    }
}
