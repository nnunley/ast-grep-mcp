use crate::config::ServiceConfig;
use crate::errors::ServiceError;
use crate::pattern::{MatchOptions, PatternMatcher};
use crate::preview::{PAGE_BYTE_BUDGET, PreviewFile, PreviewStore, content_hash, expired_message};
use crate::rules::{RuleEvaluator, RuleReplaceParam, RuleSearchParam, parse_rule_config};
use crate::search::SearchService;
use crate::types::*;
use ast_grep_language::SupportLang as Language;
use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;

#[derive(Clone)]
pub struct ReplaceService {
    #[allow(dead_code)]
    config: ServiceConfig,
    pattern_matcher: PatternMatcher,
    #[allow(dead_code)]
    rule_evaluator: RuleEvaluator,
    search_service: SearchService,
    previews: Arc<PreviewStore>,
    /// Held for a whole apply and around every plain write, so file writes never interleave.
    write_lock: Arc<tokio::sync::Mutex<()>>,
}

/// Files collected for one preview page, kept within `PAGE_BYTE_BUDGET`.
#[derive(Default)]
struct PreviewPage {
    files: Vec<PreviewFile>,
    skipped: Vec<SkippedFile>,
    bytes: usize,
}

impl PreviewPage {
    /// Adds a file, or returns false when it would overflow a page that already holds one.
    /// A file too large for any page is recorded as skipped instead.
    fn add(&mut self, file: PreviewFile) -> bool {
        let size = file.stored_bytes();
        if size > PAGE_BYTE_BUDGET {
            self.skipped.push(SkippedFile {
                file_path: file.path,
                stored_bytes: size,
            });
            return true;
        }
        if !self.files.is_empty() && self.bytes + size > PAGE_BYTE_BUDGET {
            return false;
        }
        self.bytes += size;
        self.files.push(file);
        true
    }
}

/// Substitute `$NAME` variables in a rule `fix` template; unknown names stay as written.
fn render_fix(template: &str, vars: &HashMap<String, String>) -> String {
    static VARIABLE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"\$([A-Z_][A-Z0-9_]*)").unwrap());
    VARIABLE
        .replace_all(template, |caps: &regex::Captures| {
            vars.get(&caps[1])
                .cloned()
                .unwrap_or_else(|| caps[0].to_string())
        })
        .into_owned()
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
            previews: Arc::new(PreviewStore::default()),
            write_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub fn previews(&self) -> Arc<PreviewStore> {
        self.previews.clone()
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

    /// Write a stored preview to disk, all or nothing.
    ///
    /// Refuses, writing nothing, when any file no longer matches the content the
    /// preview was made from. If a write fails, files already written are restored.
    /// The preview is removed only after every file was written.
    pub async fn apply_preview(&self, id: &str) -> Result<FileReplaceResult, ServiceError> {
        // Held through check, write, restore and removal: a second apply of a preview
        // of the same file must see the first one's result, not the original content.
        let _guard = self.write_lock.lock().await;
        let preview = self
            .previews
            .get(id)
            .ok_or_else(|| ServiceError::Internal(expired_message(id)))?;

        let mut changed = Vec::new();
        for file in &preview.files {
            match tokio::fs::read_to_string(&file.path).await {
                Ok(current) if content_hash(&current) == file.original_hash => {}
                _ => changed.push(file.path.as_str()),
            }
        }
        if !changed.is_empty() {
            let files = changed.join(", ");
            return Err(ServiceError::Internal(format!(
                "Nothing was written. These files have changed or gone missing since the preview: {files}. Run the dry run again to get a new preview."
            )));
        }

        for (written, file) in preview.files.iter().enumerate() {
            let Err(error) = tokio::fs::write(&file.path, &file.new_content).await else {
                continue;
            };
            // The failing file may have been truncated before the error, so it is
            // restored too. Then every file touched is re-read to prove the restore.
            let touched = &preview.files[..=written];
            for done in touched {
                let _ = tokio::fs::write(&done.path, &done.original).await;
            }
            let mut stuck = Vec::new();
            for done in touched {
                match tokio::fs::read_to_string(&done.path).await {
                    Ok(now) if content_hash(&now) == done.original_hash => {}
                    _ => stuck.push(done.path.as_str()),
                }
            }
            let path = &file.path;
            let message = if stuck.is_empty() {
                format!(
                    "Could not write {path}: {error}. The files already written were restored and checked, so nothing changed. The preview is kept."
                )
            } else {
                let files = stuck.join(", ");
                format!(
                    "Could not write {path}: {error}. Restoring failed; these files no longer hold their original content: {files}. The preview is kept."
                )
            };
            return Err(ServiceError::Internal(message));
        }

        self.previews.remove(id);

        let summary_results: Vec<FileSummaryResult> = preview
            .files
            .iter()
            .map(|file| FileSummaryResult {
                file_path: file.path.clone(),
                file_size_bytes: file.new_content.len() as u64,
                total_changes: file.changes,
                lines_changed: 0,
                file_hash: file.original_hash.clone(),
                sample_changes: vec![],
            })
            .collect();
        Ok(FileReplaceResult {
            file_results: vec![],
            total_files_found: summary_results.len(),
            files_with_changes: summary_results.len(),
            total_changes: summary_results.iter().map(|f| f.total_changes).sum(),
            summary_results,
            next_cursor: None,
            dry_run: false,
            preview_id: Some(id.to_string()),
            skipped_files: vec![],
            stopped_at_size_limit: false,
        })
    }

    pub async fn file_replace(
        &self,
        param: FileReplaceParam,
    ) -> Result<FileReplaceResult, ServiceError> {
        if let Some(id) = &param.preview_id {
            return self.apply_preview(id).await;
        }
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
                preview_id: None,
                skipped_files: vec![],
                stopped_at_size_limit: false,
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

        // A plain write holds the lock from read to write, so it cannot interleave with an apply.
        let _guard = if param.dry_run {
            None
        } else {
            Some(self.write_lock.lock().await)
        };

        let mut page = PreviewPage::default();
        let mut next_cursor = search_results.next_cursor;
        let mut stopped_at_size_limit = false;
        let mut last_examined: Option<String> = None;

        for file_match_result in search_results.matches {
            let file_path = file_match_result.file_path;
            let original_content = tokio::fs::read_to_string(&file_path).await.map_err(|e| {
                ServiceError::FileIoError {
                    message: e.to_string(),
                    path: file_path.clone(),
                }
            })?;

            let options = || {
                MatchOptions::default()
                    .selector(param.selector.as_deref())
                    .context(param.context.as_deref())
                    .strictness(param.strictness)
            };
            let new_code = self.pattern_matcher.replace_with_options(
                &original_content,
                &param.pattern,
                &param.replacement,
                lang,
                options(),
            )?;
            if new_code == original_content {
                last_examined = Some(file_path);
                continue;
            }
            let changes = self.pattern_matcher.replacement_changes(
                &original_content,
                &param.pattern,
                &param.replacement,
                lang,
                options(),
            )?;
            let file_hash = content_hash(&original_content);
            let file_size_bytes = original_content.len() as u64;

            if param.dry_run {
                let file = PreviewFile {
                    path: file_path.clone(),
                    original: original_content,
                    original_hash: file_hash.clone(),
                    new_content: new_code,
                    changes: changes.len(),
                };
                if !page.add(file) {
                    stopped_at_size_limit = true;
                    next_cursor = Some(CursorResult {
                        last_file_path: last_examined.unwrap_or_default(),
                        is_complete: false,
                    });
                    break;
                }
            } else {
                tokio::fs::write(&file_path, new_code).await.map_err(|e| {
                    ServiceError::FileIoError {
                        message: e.to_string(),
                        path: file_path.clone(),
                    }
                })?;
            }

            files_with_changes += 1;
            total_changes += changes.len();
            summary_results.push(FileSummaryResult {
                file_path: file_path.clone(),
                file_size_bytes,
                total_changes: changes.len(),
                lines_changed: 0, // TODO: Calculate actual lines changed
                file_hash,
                sample_changes: changes.into_iter().take(param.max_samples).collect(),
            });
            last_examined = Some(file_path);
        }

        let preview_id = (!page.files.is_empty()).then(|| self.previews.insert(page.files));

        Ok(FileReplaceResult {
            file_results: vec![], // Not used when summary_only is true
            summary_results,
            next_cursor,
            total_files_found: search_results.total_files_found,
            dry_run: param.dry_run,
            total_changes,
            files_with_changes,
            preview_id,
            skipped_files: page.skipped,
            stopped_at_size_limit,
        })
    }

    pub async fn rule_replace(
        &self,
        param: RuleReplaceParam,
    ) -> Result<FileReplaceResult, ServiceError> {
        if let Some(id) = &param.preview_id {
            return self.apply_preview(id).await;
        }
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
                preview_id: None,
                skipped_files: vec![],
                stopped_at_size_limit: false,
            });
        }

        let rule = parse_rule_config(&param.rule_config)?;

        if rule.fix.is_none() {
            return Err(ServiceError::ParserError(
                "A rule passed to rule_replace must have a 'fix' field".to_string(),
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
        let mut next_cursor = search_result.next_cursor;
        let total_files_found = search_result.total_files_found;

        // A plain write holds the lock from read to write, so it cannot interleave with an apply.
        let _guard = if param.dry_run {
            None
        } else {
            Some(self.write_lock.lock().await)
        };

        let mut file_results = Vec::new();
        let mut summary_results = Vec::new();
        let mut total_changes = 0;
        let mut files_with_changes = 0;
        let mut page = PreviewPage::default();
        let mut stopped_at_size_limit = false;
        let mut last_examined: Option<String> = None;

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

            if new_content == original_content {
                last_examined = Some(file_path);
                continue;
            }

            let file_hash = content_hash(&original_content);
            let file_size = original_content.len() as u64;

            if param.dry_run {
                let file = PreviewFile {
                    path: file_path.clone(),
                    original: original_content,
                    original_hash: file_hash.clone(),
                    new_content,
                    changes: matches.len(),
                };
                if !page.add(file) {
                    stopped_at_size_limit = true;
                    next_cursor = Some(CursorResult {
                        last_file_path: last_examined.unwrap_or_default(),
                        is_complete: false,
                    });
                    break;
                }
            } else {
                tokio::fs::write(&file_path, &new_content)
                    .await
                    .map_err(|e| ServiceError::FileIoError {
                        message: e.to_string(),
                        path: file_path.clone(),
                    })?;
            }

            files_with_changes += 1;
            let changes: Vec<ChangeResult> = matches
                .iter()
                .map(|m| ChangeResult {
                    start_line: m.start_line,
                    end_line: m.end_line,
                    start_col: m.start_col,
                    end_col: m.end_col,
                    old_text: m.text.clone(),
                    new_text: render_fix(&fix_template, &m.vars),
                })
                .collect();
            total_changes += changes.len();

            // Determine which results to include based on summary_only
            if param.summary_only {
                summary_results.push(FileSummaryResult {
                    file_path: file_path.clone(),
                    file_size_bytes: file_size,
                    total_changes: changes.len(),
                    lines_changed: changes.len(), // Simplified calculation
                    file_hash,
                    sample_changes: changes,
                });
            } else {
                file_results.push(FileDiffResult {
                    file_path: file_path.clone(),
                    file_size_bytes: file_size,
                    changes,
                    total_changes: matches.len(),
                    file_hash,
                });
            }
            last_examined = Some(file_path);
        }

        let preview_id = (!page.files.is_empty()).then(|| self.previews.insert(page.files));

        Ok(FileReplaceResult {
            file_results,
            summary_results,
            next_cursor,
            total_files_found,
            dry_run: param.dry_run,
            total_changes,
            files_with_changes,
            preview_id,
            skipped_files: page.skipped,
            stopped_at_size_limit,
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
                 to keep in single-node variables, or use file_replace, which supports $$$NAME."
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

        let mut edits: Vec<(usize, usize, String)> = matches
            .iter()
            .filter_map(|m| {
                let start = offset(m.start_line, m.start_col)?;
                let end = offset(m.end_line, m.end_col)?;
                Some((start, end, render_fix(fix_template, &m.vars)))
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
