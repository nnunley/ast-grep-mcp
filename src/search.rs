use crate::config::ServiceConfig;
use crate::errors::ServiceError;
use crate::path_validation::validate_path_pattern;
use crate::pattern::{MatchOptions, PatternMatcher};
use crate::rules::engine::{Rule, check_rule, runnable_collection};
use crate::rules::{RuleEvaluator, RuleSearchParam};
use crate::types::*;

use ast_grep_config::RuleCollection;
use ast_grep_language::SupportLang as Language;
use globset::{Glob, GlobSetBuilder};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use walkdir::WalkDir;

#[derive(Clone)]
pub struct SearchService {
    config: ServiceConfig,
    pattern_matcher: PatternMatcher,
    rule_evaluator: RuleEvaluator,
}

impl SearchService {
    pub fn new(
        config: ServiceConfig,
        pattern_matcher: PatternMatcher,
        rule_evaluator: RuleEvaluator,
    ) -> Self {
        Self {
            config,
            pattern_matcher,
            rule_evaluator,
        }
    }

    /// Discovers and filters files based on a path pattern, size limits, and pagination cursor.
    /// Returns a tuple of (filtered_file_paths, next_cursor, total_files_found).
    async fn find_and_filter_files(
        &self,
        path_pattern: &str,
        max_file_size: u64,
        max_results: usize,
        cursor: Option<CursorParam>,
    ) -> Result<(Vec<(String, u64)>, Option<CursorResult>, usize), ServiceError> {
        // Early return if cursor indicates completion
        if let Some(ref c) = cursor
            && c.is_complete
        {
            return Ok((
                vec![],
                Some(CursorResult {
                    last_file_path: String::new(),
                    is_complete: true,
                }),
                0,
            ));
        }

        let validated_pattern = validate_path_pattern(path_pattern)?;
        // A directory means every file under it.
        let validated_pattern = if std::path::Path::new(&validated_pattern).is_dir() {
            format!("{}/**/*", validated_pattern.trim_end_matches('/'))
        } else {
            validated_pattern
        };

        // Check if this is a direct file path (not a glob pattern)
        let path = std::path::Path::new(&validated_pattern);
        if path.is_file() {
            // Validate the file is under a root directory, and report it by its
            // absolute path like files found by glob, so nothing downstream
            // (stored previews in particular) depends on the working directory.
            let file_path = self.validate_file_under_roots(&validated_pattern)?;

            // Get file metadata
            let metadata = std::fs::metadata(&file_path).map_err(|e| {
                ServiceError::Internal(format!("Failed to read file metadata: {e}"))
            })?;

            let file_paths = if metadata.len() <= max_file_size {
                vec![(file_path.clone(), metadata.len())]
            } else {
                vec![]
            };

            let total_files = file_paths.len();
            let next_cursor = Some(CursorResult {
                last_file_path: file_path,
                is_complete: true,
            });

            return Ok((file_paths, next_cursor, total_files));
        }

        let glob = Glob::new(&validated_pattern)
            .map_err(|e| ServiceError::Internal(format!("Invalid glob pattern: {e}")))?;
        let mut glob_builder = GlobSetBuilder::new();
        glob_builder.add(glob);
        let glob_set = glob_builder
            .build()
            .map_err(|e| ServiceError::Internal(format!("Failed to build glob set: {e}")))?;

        let glob_set = std::sync::Arc::new(glob_set);

        // Determine search roots and pattern
        let (search_roots, effective_glob_pattern) = if validated_pattern.starts_with('/') {
            // Absolute path pattern - check if it's within any root
            let mut found_root = None;
            let mut relative_pattern = None;

            // Try to extract the directory part of the pattern to canonicalize it
            let pattern_parts: Vec<&str> = validated_pattern.split('/').collect();
            let mut dir_end_idx = pattern_parts.len();

            // Find where the glob pattern starts (contains *, ?, [, etc.)
            for (i, part) in pattern_parts.iter().enumerate() {
                if part.contains('*') || part.contains('?') || part.contains('[') {
                    dir_end_idx = i;
                    break;
                }
            }

            // Build the directory path and glob suffix
            let dir_path = pattern_parts[..dir_end_idx].join("/");
            let glob_suffix = if dir_end_idx < pattern_parts.len() {
                pattern_parts[dir_end_idx..].join("/")
            } else {
                String::new()
            };

            // Try to canonicalize the directory part
            let canonical_pattern_dir =
                if let Ok(canonical) = std::path::Path::new(&dir_path).canonicalize() {
                    canonical.to_string_lossy().to_string()
                } else {
                    dir_path
                };

            for root in &self.config.root_directories {
                if let Ok(canonical_root) = root.canonicalize() {
                    let root_str = canonical_root.to_string_lossy();
                    if canonical_pattern_dir.starts_with(root_str.as_ref()) {
                        found_root = Some(root.clone());
                        // Extract the relative pattern from the root
                        let relative_dir = canonical_pattern_dir
                            .strip_prefix(root_str.as_ref())
                            .unwrap_or(&canonical_pattern_dir);
                        let relative_dir = relative_dir.strip_prefix('/').unwrap_or(relative_dir);

                        // Combine relative directory with glob suffix
                        relative_pattern = Some(if glob_suffix.is_empty() {
                            relative_dir.to_string()
                        } else if relative_dir.is_empty() {
                            glob_suffix
                        } else {
                            format!("{relative_dir}/{glob_suffix}")
                        });
                        break;
                    }
                }
            }

            match (found_root, relative_pattern) {
                (Some(root), Some(pattern)) => {
                    // Pattern is within an allowed root
                    (vec![root], pattern)
                }
                _ => {
                    // Absolute path is not within any allowed root
                    return Err(ServiceError::Internal(
                        "Path is outside the server's root directories. Use a path relative to the project root, such as `src/**/*.rs`.".to_string(),
                    ));
                }
            }
        } else {
            // Relative pattern - search in all roots
            (
                self.config.root_directories.clone(),
                validated_pattern.clone(),
            )
        };

        // Collect all potential files first
        let all_files: Vec<(String, u64)> = search_roots
            .iter()
            .flat_map(|root_dir| {
                let root_dir_clone = root_dir.clone();
                let pattern_clone = effective_glob_pattern.clone();
                let glob_set_clone = glob_set.clone();
                WalkDir::new(root_dir)
                    .into_iter()
                    .filter_map(|e| e.ok())
                    .filter(|e| e.file_type().is_file())
                    .filter_map(move |entry| {
                        let path = entry.path();
                        let path_str = path.to_string_lossy().to_string();

                        // For relative patterns, check against relative path
                        let matches =
                            if pattern_clone.starts_with("**") || pattern_clone.contains('/') {
                                // Try matching against relative path from root
                                if let Ok(rel_path) = path.strip_prefix(&root_dir_clone) {
                                    glob_set_clone.is_match(rel_path.to_string_lossy().as_ref())
                                } else {
                                    glob_set_clone.is_match(&path_str)
                                }
                            } else {
                                // For simple patterns like "*.js", match against filename
                                if let Some(file_name) = path.file_name() {
                                    glob_set_clone.is_match(file_name.to_string_lossy().as_ref())
                                } else {
                                    false
                                }
                            };

                        if !matches {
                            return None;
                        }

                        // Check file size
                        entry
                            .metadata()
                            .ok()
                            .filter(|m| m.len() <= max_file_size)
                            .map(|m| (path_str, m.len()))
                    })
            })
            .collect();

        // Sort files for consistent pagination
        let mut sorted_files = all_files;
        sorted_files.sort_by(|a, b| a.0.cmp(&b.0));

        // Apply cursor filtering and max_results limit
        let cursor_filter = cursor.as_ref().map(|c| c.last_file_path.clone());
        let mut paginated_files: Vec<(String, u64)> = Vec::new();
        let mut files_processed_count = 0;
        // A page of zero files would never advance the cursor.
        let max_results = max_results.max(1);

        for (path_str, file_size) in sorted_files.into_iter() {
            if let Some(ref start_path) = cursor_filter
                && path_str.as_str() <= start_path.as_str()
            {
                continue;
            }

            if files_processed_count >= max_results {
                // Page is full and this file remains: resume after the last file included
                let last_included = paginated_files
                    .last()
                    .map(|(path, _)| path.clone())
                    .unwrap_or_default();
                let next_cursor = Some(CursorResult {
                    last_file_path: last_included,
                    is_complete: false,
                });
                let files_count = paginated_files.len();
                return Ok((paginated_files, next_cursor, files_count));
            }

            paginated_files.push((path_str, file_size));
            files_processed_count += 1;
        }

        // If we reached here, all matching files have been processed
        let files_count = paginated_files.len();
        Ok((
            paginated_files,
            Some(CursorResult {
                last_file_path: String::new(),
                is_complete: true,
            }),
            files_count,
        ))
    }

    pub async fn search(&self, param: SearchParam) -> Result<SearchResult, ServiceError> {
        let lang = Language::from_str(&param.language)
            .map_err(|_| ServiceError::unsupported_language(&param.language))?;

        // Regular search
        let matches = self.pattern_matcher.search_with_options(
            &param.code,
            &param.pattern,
            lang,
            MatchOptions::default()
                .selector(param.selector.as_deref())
                .context(param.context.as_deref())
                .strictness(param.strictness),
        )?;
        let matches = crate::context_lines::extract_context_lines(
            &param.code,
            &matches,
            param.context_before,
            param.context_after,
            param.context_lines,
        );

        Ok(SearchResult {
            matches,
            matches_summary: None,
        })
    }

    pub async fn file_search(
        &self,
        param: FileSearchParam,
    ) -> Result<FileSearchResult, ServiceError> {
        // Early return if cursor indicates completion
        if let Some(ref cursor) = param.cursor
            && cursor.is_complete
        {
            return Ok(FileSearchResult {
                matches: vec![],
                next_cursor: Some(CursorResult {
                    last_file_path: String::new(),
                    is_complete: true,
                }),
                total_files_found: 0,
            });
        }

        let lang = Language::from_str(&param.language)
            .map_err(|_| ServiceError::unsupported_language(&param.language))?;

        let path_pattern = &param.path_pattern;
        let mut file_results = Vec::new();

        let (file_paths, next_cursor, total_files_found) = self
            .find_and_filter_files(
                path_pattern,
                param.max_file_size,
                param.max_results,
                param.cursor,
            )
            .await?;

        for (file_path, _) in file_paths {
            let content = match std::fs::read_to_string(&file_path) {
                Ok(content) => content,
                Err(_) => continue,
            };

            // Regular search
            let matches = self.pattern_matcher.search_with_options(
                &content,
                &param.pattern,
                lang,
                MatchOptions::default()
                    .selector(param.selector.as_deref())
                    .context(param.context.as_deref())
                    .strictness(param.strictness),
            )?;
            let matches = crate::context_lines::extract_context_lines(
                &content,
                &matches,
                param.context_before,
                param.context_after,
                param.context_lines,
            );

            if !matches.is_empty() {
                file_results.push(FileMatchResult {
                    file_path: file_path.clone(),
                    file_size_bytes: content.len() as u64,
                    matches,
                    file_hash: String::new(),
                });
            }
        }

        Ok(FileSearchResult {
            matches: file_results,
            next_cursor,
            total_files_found,
        })
    }

    pub async fn rule_search(
        &self,
        param: RuleSearchParam,
    ) -> Result<FileSearchResult, ServiceError> {
        // Check if cursor indicates completion
        if let Some(ref cursor) = param.cursor
            && cursor.is_complete
        {
            return Ok(FileSearchResult {
                matches: vec![],
                next_cursor: Some(CursorResult {
                    last_file_path: String::new(),
                    is_complete: true,
                }),
                total_files_found: 0,
            });
        }

        let rules = runnable_collection(check_rule(&param.rule_config)?)?;
        let path_pattern = param.path_pattern.as_deref().unwrap_or("**/*");
        let mut file_results = Vec::new();

        let (file_paths, next_cursor, total_files_found) = self
            .rule_files(
                &rules,
                path_pattern,
                param.max_file_size,
                param.max_results,
                param.cursor,
            )
            .await?;

        for (file_path, rule) in file_paths {
            let content = match std::fs::read_to_string(&file_path) {
                Ok(content) => content,
                Err(_) => continue,
            };

            let matches = self.rule_evaluator.find_matches(rule, &content);

            if !matches.is_empty() {
                file_results.push(FileMatchResult {
                    file_path: file_path.clone(),
                    file_size_bytes: content.len() as u64,
                    matches,
                    file_hash: String::new(),
                });
            }
        }

        Ok(FileSearchResult {
            matches: file_results,
            next_cursor,
            total_files_found,
        })
    }

    /// One page of the files under `path_pattern` that the rule in `rules` runs on, each with
    /// that rule. Paging and the total count are those of `find_and_filter_files`; files of
    /// another language, or excluded by the rule's `files`/`ignores`, are dropped from the page.
    pub(crate) async fn rule_files<'a>(
        &self,
        rules: &'a RuleCollection<Language>,
        path_pattern: &str,
        max_file_size: u64,
        max_results: usize,
        cursor: Option<CursorParam>,
    ) -> Result<(Vec<(String, &'a Rule)>, Option<CursorResult>, usize), ServiceError> {
        let (file_paths, next_cursor, total_files_found) = self
            .find_and_filter_files(path_pattern, max_file_size, max_results, cursor)
            .await?;
        let mut selected = Vec::new();
        for (file_path, _) in file_paths {
            let relative = self.path_under_root(&file_path)?;
            if let Some(rule) = rules.for_path(&relative).into_iter().next() {
                selected.push((file_path, rule));
            }
        }
        Ok((selected, next_cursor, total_files_found))
    }

    /// `file_path` relative to the root directory holding it, for matching a rule's
    /// `files`/`ignores` globs.
    fn path_under_root(&self, file_path: &str) -> Result<PathBuf, ServiceError> {
        let path = Path::new(file_path);
        for root in &self.config.root_directories {
            if let Ok(relative) = path.strip_prefix(root) {
                return Ok(relative.to_path_buf());
            }
        }
        // Roots or paths may be given through symlinks or as relative paths.
        if let Ok(canonical) = path.canonicalize() {
            for root in &self.config.root_directories {
                if let Ok(canonical_root) = root.canonicalize()
                    && let Ok(relative) = canonical.strip_prefix(&canonical_root)
                {
                    return Ok(relative.to_path_buf());
                }
            }
        }
        Err(ServiceError::Internal(format!(
            "{file_path} is not under a root directory"
        )))
    }

    /// Checks that `file_path` lies under a root directory and returns it as an
    /// absolute path. A relative path is made absolute against the working
    /// directory; symlinks are left as given.
    fn validate_file_under_roots(&self, file_path: &str) -> Result<String, ServiceError> {
        let path = std::path::Path::new(file_path);
        let canonical_path = path
            .canonicalize()
            .map_err(|e| ServiceError::Internal(format!("Could not resolve path: {e}")))?;
        let absolute_path = std::path::absolute(path)
            .map_err(|e| ServiceError::Internal(format!("Could not make path absolute: {e}")))?;

        for root in &self.config.root_directories {
            if let Ok(canonical_root) = root.canonicalize()
                && canonical_path.starts_with(&canonical_root)
            {
                return Ok(absolute_path.to_string_lossy().into_owned());
            }
        }

        Err(ServiceError::Internal(
            "The file is outside the allowed directories".to_string(),
        ))
    }
}
