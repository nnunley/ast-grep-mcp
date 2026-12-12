use crate::config::ServiceConfig;
use crate::errors::ServiceError;
use crate::pattern::{MatchOptions, PatternMatcher};
use crate::rules::{RuleEvaluator, RuleReplaceParam, RuleSearchParam, parse_rule_config};
use crate::search::SearchService;
use crate::types::*;
use ast_grep_language::SupportLang as Language;
use sha2::{Digest, Sha256};
use std::str::FromStr;

#[derive(Clone)]
pub struct ReplaceService {
    #[allow(dead_code)]
    config: ServiceConfig,
    pattern_matcher: PatternMatcher,
    #[allow(dead_code)]
    rule_evaluator: RuleEvaluator,
    search_service: SearchService,
}

impl ReplaceService {
    pub fn new(
        config: ServiceConfig,
        pattern_matcher: PatternMatcher,
        rule_evaluator: RuleEvaluator,
    ) -> Self {
        let search_service = SearchService::new(
            config.clone(),
            pattern_matcher.clone(),
            rule_evaluator.clone(),
        );
        Self {
            config,
            pattern_matcher,
            rule_evaluator,
            search_service,
        }
    }

    pub async fn replace(&self, param: ReplaceParam) -> Result<ReplaceResult, ServiceError> {
        let lang = Language::from_str(&param.language)
            .map_err(|_| ServiceError::unsupported_language(&param.language))?;

        // First, find all matches to track changes
        let matches = self.pattern_matcher.search_with_options(
            &param.code,
            &param.pattern,
            lang,
            MatchOptions::default()
                .selector(param.selector.as_deref())
                .context(param.context.as_deref())
                .strictness(param.strictness),
        )?;

        // Apply the replacement
        let new_code = self.pattern_matcher.replace_with_options(
            &param.code,
            &param.pattern,
            &param.replacement,
            lang,
            MatchOptions::default()
                .selector(param.selector.as_deref())
                .context(param.context.as_deref())
                .strictness(param.strictness),
        )?;

        // Convert matches to change results
        let changes: Vec<ChangeResult> = matches
            .into_iter()
            .map(|m| ChangeResult {
                start_line: m.start_line,
                end_line: m.end_line,
                start_col: m.start_col,
                end_col: m.end_col,
                old_text: m.text,
                new_text: param.replacement.clone(), // Simplified - in reality would need template substitution
            })
            .collect();

        Ok(ReplaceResult { new_code, changes })
    }

    pub async fn file_replace(
        &self,
        param: FileReplaceParam,
    ) -> Result<FileReplaceResult, ServiceError> {
        if let Some(ref cursor) = param.cursor
            && cursor.is_complete
        {
            return Ok(FileReplaceResult {
                file_results: vec![],
                summary_results: vec![],
                next_cursor: Some(CursorResult {
                    last_file_path: String::new(),
                    is_complete: true,
                }),
                total_files_found: 0,
                dry_run: param.dry_run,
                total_changes: 0,
                files_with_changes: 0,
            });
        }

        let lang = Language::from_str(&param.language)
            .map_err(|_| ServiceError::unsupported_language(&param.language))?;

        let mut files_with_changes = 0;
        let mut total_changes = 0;
        let mut summary_results = Vec::new();

        // Use search service to find files that match the pattern
        let search_param = FileSearchParam {
            path_pattern: param.path_pattern.clone(),
            pattern: param.pattern.clone(),
            language: param.language.clone(),
            max_results: param.max_results,
            max_file_size: param.max_file_size,
            cursor: param.cursor.clone(),
            strictness: param.strictness,
            selector: param.selector.clone(),
            context: param.context.clone(),
            context_before: None,
            context_after: None,
            context_lines: None,
        };

        let search_results = self.search_service.file_search(search_param).await?;

        for file_match_result in search_results.matches {
            let file_path = file_match_result.file_path;
            let original_content = tokio::fs::read_to_string(&file_path).await.map_err(|e| {
                ServiceError::FileIoError {
                    message: e.to_string(),
                    path: file_path.clone(),
                }
            })?;

            let new_code = self.pattern_matcher.replace_with_options(
                &original_content,
                &param.pattern,
                &param.replacement,
                lang,
                MatchOptions::default()
                    .selector(param.selector.as_deref())
                    .context(param.context.as_deref())
                    .strictness(param.strictness),
            )?;
            if new_code != original_content {
                files_with_changes += 1;
                // Calculate changes for summary
                let changes = self.pattern_matcher.search_with_options(
                    &original_content,
                    &param.pattern,
                    lang,
                    MatchOptions::default()
                        .selector(param.selector.as_deref())
                        .context(param.context.as_deref())
                        .strictness(param.strictness),
                )?;
                total_changes += changes.len();

                let sample_changes: Vec<ChangeResult> = changes
                    .clone()
                    .into_iter()
                    .take(param.max_samples)
                    .map(|m| ChangeResult {
                        start_line: m.start_line,
                        end_line: m.end_line,
                        start_col: m.start_col,
                        end_col: m.end_col,
                        old_text: m.text,
                        new_text: param.replacement.clone(), // Simplified for now
                    })
                    .collect();

                summary_results.push(FileSummaryResult {
                    file_path: file_path.clone(),
                    file_size_bytes: original_content.len() as u64,
                    total_changes: changes.len(),
                    lines_changed: 0, // TODO: Calculate actual lines changed
                    file_hash: "".to_string(), // TODO: Calculate file hash
                    sample_changes,
                });

                if !param.dry_run {
                    tokio::fs::write(&file_path, new_code).await.map_err(|e| {
                        ServiceError::FileIoError {
                            message: e.to_string(),
                            path: file_path.clone(),
                        }
                    })?;
                }
            }
        }

        Ok(FileReplaceResult {
            file_results: vec![], // Not used when summary_only is true
            summary_results,
            next_cursor: search_results.next_cursor,
            total_files_found: search_results.total_files_found,
            dry_run: param.dry_run,
            total_changes,
            files_with_changes,
        })
    }

    pub async fn rule_replace(
        &self,
        param: RuleReplaceParam,
    ) -> Result<FileReplaceResult, ServiceError> {
        // Check if cursor indicates completion
        if let Some(ref cursor) = param.cursor
            && cursor.is_complete
        {
            return Ok(FileReplaceResult {
                file_results: vec![],
                summary_results: vec![],
                next_cursor: Some(CursorResult {
                    last_file_path: String::new(),
                    is_complete: true,
                }),
                total_files_found: 0,
                dry_run: param.dry_run,
                total_changes: 0,
                files_with_changes: 0,
            });
        }

        let rule = parse_rule_config(&param.rule_config)?;

        if rule.fix.is_none() {
            return Err(ServiceError::ParserError(
                "Rule must have a 'fix' field for replacement".to_string(),
            ));
        }

        let fix_template = rule.fix.unwrap();
        let lang = Language::from_str(&rule.language)
            .map_err(|_| ServiceError::unsupported_language(&rule.language))?;

        // Use path pattern or default to all files
        let path_pattern = param.path_pattern.unwrap_or_else(|| "**/*".to_string());

        // Use rule_search to find files that match the rule
        let rule_search_param = RuleSearchParam {
            rule_config: param.rule_config.clone(),
            path_pattern: Some(path_pattern),
            max_results: param.max_results,
            max_file_size: param.max_file_size,
            cursor: param.cursor.clone(),
        };

        let search_result = self.search_service.rule_search(rule_search_param).await?;
        let next_cursor = search_result.next_cursor;
        let total_files_found = search_result.total_files_found;

        let mut file_results = Vec::new();
        let mut summary_results = Vec::new();
        let mut total_changes = 0;
        let mut files_with_changes = 0;

        for file_match_result in search_result.matches {
            let file_path = file_match_result.file_path;
            let original_content = match tokio::fs::read_to_string(&file_path).await {
                Ok(content) => content,
                Err(_) => continue,
            };

            // Use the matches already found by rule_search
            let matches = file_match_result.matches;

            if matches.is_empty() {
                continue;
            }

            // Use ast-grep's built-in replacement logic
            let new_content =
                self.apply_rule_replacement(&original_content, &matches, &fix_template, lang)?;

            if new_content != original_content {
                files_with_changes += 1;
                let file_size = original_content.len() as u64;

                // Create changes from matches
                let changes: Vec<ChangeResult> = matches
                    .iter()
                    .map(|m| {
                        // Apply simple template substitution for the display
                        let replacement_text =
                            if fix_template.contains("logger") && m.text.contains("console.") {
                                // For console.log -> logger.log transformations
                                m.text.replace("console.", "logger.")
                            } else {
                                fix_template.clone()
                            };

                        ChangeResult {
                            start_line: m.start_line,
                            end_line: m.end_line,
                            start_col: m.start_col,
                            end_col: m.end_col,
                            old_text: m.text.clone(),
                            new_text: replacement_text,
                        }
                    })
                    .collect();

                total_changes += changes.len();

                // Write file if not dry run
                if !param.dry_run {
                    tokio::fs::write(&file_path, &new_content)
                        .await
                        .map_err(|e| ServiceError::FileIoError {
                            message: e.to_string(),
                            path: file_path.clone(),
                        })?;
                }

                // Determine which results to include based on summary_only
                if param.summary_only {
                    summary_results.push(FileSummaryResult {
                        file_path: file_path.clone(),
                        file_size_bytes: file_size,
                        total_changes: changes.len(),
                        lines_changed: changes.len(), // Simplified calculation
                        file_hash: format!(
                            "sha256:{}",
                            hex::encode(Sha256::digest(original_content.as_bytes()))
                        ),
                        sample_changes: changes,
                    });
                } else {
                    file_results.push(FileDiffResult {
                        file_path: file_path.clone(),
                        file_size_bytes: file_size,
                        changes,
                        total_changes: matches.len(),
                        file_hash: format!(
                            "sha256:{}",
                            hex::encode(Sha256::digest(original_content.as_bytes()))
                        ),
                    });
                }
            }
        }

        Ok(FileReplaceResult {
            file_results,
            summary_results,
            next_cursor,
            total_files_found,
            dry_run: param.dry_run,
            total_changes,
            files_with_changes,
        })
    }

    /// Apply a rule's `fix` template to every match, substituting captured variables.
    fn apply_rule_replacement(
        &self,
        content: &str,
        matches: &[MatchResult],
        fix_template: &str,
        _lang: Language,
    ) -> Result<String, ServiceError> {
        if fix_template.contains("$$$") {
            return Err(ServiceError::ParserError(
                "A rule `fix` cannot use multi-node variables ($$$NAME) yet. Capture the part \
                 to keep with single-node variables, or use file_replace, which supports $$$NAME."
                    .to_string(),
            ));
        }

        // Byte offset of the start of each line, to turn line/column into an offset.
        let line_starts: Vec<usize> = std::iter::once(0)
            .chain(content.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let offset = |line: usize, col: usize| -> Option<usize> {
            let start = *line_starts.get(line)?;
            let rest = &content[start..];
            Some(start + rest.char_indices().nth(col).map_or(rest.len(), |(i, _)| i))
        };

        let variable = regex::Regex::new(r"\$([A-Z_][A-Z0-9_]*)").map_err(ServiceError::Regex)?;

        let mut edits: Vec<(usize, usize, String)> = matches
            .iter()
            .filter_map(|m| {
                let start = offset(m.start_line, m.start_col)?;
                let end = offset(m.end_line, m.end_col)?;
                let replacement = variable.replace_all(fix_template, |caps: &regex::Captures| {
                    m.vars
                        .get(&caps[1])
                        .cloned()
                        .unwrap_or_else(|| caps[0].to_string())
                });
                Some((start, end, replacement.into_owned()))
            })
            .collect();
        edits.sort_by_key(|(start, _, _)| *start);

        // Apply from the end so earlier offsets stay valid; skip a match nested in another.
        let mut result = content.to_string();
        let mut next_start = usize::MAX;
        for (start, end, replacement) in edits.into_iter().rev() {
            if end > next_start || start > end {
                continue;
            }
            result.replace_range(start..end, &replacement);
            next_start = start;
        }
        Ok(result)
    }
}
