use crate::config::ServiceConfig;
use crate::errors::ServiceError;
use crate::pattern::{MatchOptions, PatternMatcher};
use crate::preview::{PAGE_BYTE_BUDGET, PreviewFile, PreviewStore, content_hash, expired_message};
use crate::rules::engine::{Rewrite, check_rule, runnable_collection};
use crate::rules::{RuleEvaluator, RuleReplaceParam};
use crate::search::SearchService;
use crate::types::*;
use ast_grep_language::SupportLang as Language;
use std::str::FromStr;
use std::sync::Arc;

#[derive(Clone)]
pub struct ReplaceService {
    #[allow(dead_code)]
    config: ServiceConfig,
    pattern_matcher: PatternMatcher,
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

        let rule = check_rule(&param.rule_config)?;
        if rule.fixer.is_empty() {
            return Err(ServiceError::ParserError(
                "rule_replace needs a rule with a fix".to_string(),
            ));
        }
        let rules = runnable_collection(rule)?;
        let path_pattern = param.path_pattern.as_deref().unwrap_or("**/*");

        let (file_paths, mut next_cursor, total_files_found) = self
            .search_service
            .rule_files(
                &rules,
                path_pattern,
                param.max_file_size,
                param.max_results,
                param.cursor.clone(),
            )
            .await?;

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

        for (file_path, rule) in file_paths {
            let original_content = match tokio::fs::read_to_string(&file_path).await {
                Ok(content) => content,
                Err(_) => continue,
            };

            let Some(Rewrite {
                new_code: new_content,
                changes,
            }) = self.rule_evaluator.rewrite(rule, &original_content)?
            else {
                last_examined = Some(file_path);
                continue;
            };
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
                tokio::fs::write(&file_path, &new_content)
                    .await
                    .map_err(|e| ServiceError::FileIoError {
                        message: e.to_string(),
                        path: file_path.clone(),
                    })?;
            }

            files_with_changes += 1;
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
                    total_changes: changes.len(),
                    changes,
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
}
