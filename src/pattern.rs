//! # Pattern Matching Module
//!
//! Provides pattern compilation and matching functionality with caching support
//! for efficient repeated pattern searches.

use crate::errors::ServiceError;
use crate::search_match::SearchMatches;
use crate::types::{
    ChangeResult, CursorResult, FileMatchResult, FileSearchParam, FileSearchResult, MatchResult,
    MatchStrictness,
};
use ast_grep_core::tree_sitter::StrDoc;
use ast_grep_core::{AstGrep, Pattern};
use ast_grep_language::SupportLang as Language;
use globset::Glob;
use lru::LruCache;
use sha2::{Digest, Sha256};
use std::num::NonZeroUsize;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use tokio::fs;
use walkdir::WalkDir;

/// How a pattern is turned into a matcher: see [`PatternMatcher::search_with_options`].
#[derive(Debug, Clone, Copy, Default)]
pub struct MatchOptions<'a> {
    /// Node kind to match inside the pattern (or inside `context`).
    pub selector: Option<&'a str>,
    /// Surrounding code to parse the pattern in; needs `selector`.
    pub context: Option<&'a str>,
    /// How closely the target must follow the pattern; `None` is ast-grep's default.
    pub strictness: Option<MatchStrictness>,
}

impl<'a> MatchOptions<'a> {
    /// Match the node of this kind inside the pattern (or inside `context`).
    pub fn selector(mut self, selector: impl Into<Option<&'a str>>) -> Self {
        self.selector = selector.into();
        self
    }

    /// Parse the pattern inside this surrounding code; needs a selector.
    pub fn context(mut self, context: impl Into<Option<&'a str>>) -> Self {
        self.context = context.into();
        self
    }

    /// How closely the target must follow the pattern.
    pub fn strictness(mut self, strictness: impl Into<Option<MatchStrictness>>) -> Self {
        self.strictness = strictness.into();
        self
    }
}

#[derive(Clone)]
pub struct PatternMatcher {
    pattern_cache: Arc<Mutex<LruCache<String, Pattern>>>,
}

impl Default for PatternMatcher {
    fn default() -> Self {
        let cache_size = NonZeroUsize::new(1000).unwrap(); // Default cache size
        Self {
            pattern_cache: Arc::new(Mutex::new(LruCache::new(cache_size))),
        }
    }
}

impl PatternMatcher {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_cache(cache: Arc<Mutex<LruCache<String, Pattern>>>) -> Self {
        Self {
            pattern_cache: cache,
        }
    }

    pub fn get_cache(&self) -> Arc<Mutex<LruCache<String, Pattern>>> {
        self.pattern_cache.clone()
    }

    pub fn search(
        &self,
        code: &str,
        pattern: &str,
        lang: Language,
    ) -> Result<Vec<MatchResult>, ServiceError> {
        self.search_with_options(code, pattern, lang, MatchOptions::default())
    }

    pub fn search_with_options(
        &self,
        code: &str,
        pattern: &str,
        lang: Language,
        options: MatchOptions<'_>,
    ) -> Result<Vec<MatchResult>, ServiceError> {
        let ast = AstGrep::new(code, lang);
        let pattern = self.resolve_pattern(pattern, lang, options)?;

        let matches: Vec<MatchResult> = ast
            .root()
            .find_all(pattern)
            .map(|node| MatchResult::from_node_match(&node))
            .collect();

        Ok(matches)
    }

    /// Search and return native SearchMatch objects that retain AST information
    pub fn search_native<'a>(
        &self,
        ast: &'a AstGrep<StrDoc<Language>>,
        pattern: &str,
        lang: Language,
        options: MatchOptions<'_>,
    ) -> Result<SearchMatches<'a>, ServiceError> {
        let pattern = self.resolve_pattern(pattern, lang, options)?;

        let matches = SearchMatches::from_node_matches(ast.root().find_all(pattern));
        Ok(matches)
    }

    pub fn replace(
        &self,
        code: &str,
        pattern: &str,
        replacement: &str,
        lang: Language,
    ) -> Result<String, ServiceError> {
        self.replace_with_options(code, pattern, replacement, lang, MatchOptions::default())
    }

    pub fn replace_with_options(
        &self,
        code: &str,
        pattern: &str,
        replacement: &str,
        lang: Language,
        options: MatchOptions<'_>,
    ) -> Result<String, ServiceError> {
        let edits = self.replacement_edits(code, pattern, replacement, lang, options)?;
        let mut result = code.to_string();

        // Apply edits in reverse order to maintain correct offsets
        for (start, end, inserted) in edits.into_iter().rev() {
            result.replace_range(start..end, &inserted);
        }

        Ok(result)
    }

    /// Every edit the replacement makes, as a changed `ChangeResult` per edit: `old_text` is
    /// the replaced source, `new_text` the inserted text, positions are 0-based line and
    /// character column. Uses the same edits as `replace_with_options`.
    pub fn replacement_changes(
        &self,
        code: &str,
        pattern: &str,
        replacement: &str,
        lang: Language,
        options: MatchOptions<'_>,
    ) -> Result<Vec<ChangeResult>, ServiceError> {
        let edits = self.replacement_edits(code, pattern, replacement, lang, options)?;
        let line_starts: Vec<usize> = std::iter::once(0)
            .chain(code.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let position = |offset: usize| {
            let line = line_starts.partition_point(|&start| start <= offset) - 1;
            (line, code[line_starts[line]..offset].chars().count())
        };
        Ok(edits
            .into_iter()
            .map(|(start, end, inserted)| {
                let (start_line, start_col) = position(start);
                let (end_line, end_col) = position(end);
                ChangeResult {
                    start_line,
                    end_line,
                    start_col,
                    end_col,
                    old_text: code[start..end].to_string(),
                    new_text: inserted,
                }
            })
            .collect())
    }

    /// The edits (start byte, end byte, inserted text) that `replacement` makes to `code`.
    fn replacement_edits(
        &self,
        code: &str,
        pattern: &str,
        replacement: &str,
        lang: Language,
        options: MatchOptions<'_>,
    ) -> Result<Vec<(usize, usize, String)>, ServiceError> {
        let ast = AstGrep::new(code, lang);
        let pattern = self.resolve_pattern(pattern, lang, options)?;
        ast.root()
            .replace_all(pattern, replacement)
            .into_iter()
            .map(|edit| {
                let inserted = String::from_utf8(edit.inserted_text).map_err(|e| {
                    ServiceError::ParserError(format!("Replacement is not valid UTF-8: {e}"))
                })?;
                Ok((edit.position, edit.position + edit.deleted_length, inserted))
            })
            .collect()
    }

    /// Build the matcher for a request.
    ///
    /// With a `selector`, the pattern text is parsed as a larger snippet and the node of
    /// kind `selector` inside it becomes the matcher. The snippet is `context` when given,
    /// otherwise `pattern` itself.
    ///
    /// `strictness` sets how closely the target must follow the pattern; `None` keeps
    /// ast-grep's default (smart).
    fn resolve_pattern(
        &self,
        pattern: &str,
        lang: Language,
        options: MatchOptions<'_>,
    ) -> Result<Pattern, ServiceError> {
        let MatchOptions {
            selector,
            context,
            strictness,
        } = options;
        let pattern = match (selector, context) {
            (Some(selector), context) => self.get_or_create_contextual_pattern(
                pattern,
                selector,
                context.unwrap_or(pattern),
                lang,
            ),
            (None, Some(_)) => Err(ServiceError::ParserError(
                "`context` only takes effect together with `selector`. Pass the node kind to \
                 match as `selector` (generate_ast lists node kinds), or drop `context`."
                    .to_string(),
            )),
            (None, None) => self.get_or_create_pattern(pattern, lang),
        }?;
        // Cached patterns keep the default strictness; the requested level is applied per call.
        Ok(match strictness {
            Some(strictness) => pattern.with_strictness(strictness.into()),
            None => pattern,
        })
    }

    fn get_or_create_pattern(
        &self,
        pattern_str: &str,
        lang: Language,
    ) -> Result<Pattern, ServiceError> {
        let cache_key = format!("{lang}:{pattern_str}");

        // Try to get from cache first
        {
            let mut cache = self.pattern_cache.lock().unwrap();
            if let Some(pattern) = cache.get(&cache_key) {
                return Ok(pattern.clone());
            }
        }

        // Create new pattern
        let pattern = Pattern::try_new(pattern_str, lang)
            .map_err(|e| ServiceError::invalid_pattern(pattern_str, lang, e))?;

        // Store in cache
        {
            let mut cache = self.pattern_cache.lock().unwrap();
            cache.put(cache_key, pattern.clone());
        }

        Ok(pattern)
    }

    fn get_or_create_contextual_pattern(
        &self,
        pattern_str: &str,
        selector: &str,
        context: &str,
        lang: Language,
    ) -> Result<Pattern, ServiceError> {
        let cache_key = format!("{lang}:{context}:{selector}:{pattern_str}");

        // Try to get from cache first
        {
            let mut cache = self.pattern_cache.lock().unwrap();
            if let Some(pattern) = cache.get(&cache_key) {
                return Ok(pattern.clone());
            }
        }

        // Create new contextual pattern
        let pattern = Pattern::contextual(context, selector, lang)
            .map_err(|e| ServiceError::invalid_pattern(context, lang, e))?;

        // Store in cache
        {
            let mut cache = self.pattern_cache.lock().unwrap();
            cache.put(cache_key, pattern.clone());
        }

        Ok(pattern)
    }

    /// Generate AST debug string representation of code.
    pub fn generate_ast_debug_string(
        &self,
        code: &str,
        lang: Language,
    ) -> Result<String, ServiceError> {
        let ast_grep = AstGrep::new(code, lang);
        let root = ast_grep.root();

        // Create a simple text representation of the AST
        Ok(Self::format_node_simple(root, 0))
    }

    /// Generate CST (Concrete Syntax Tree) debug string with all tokens.
    pub fn generate_cst_debug_string(
        &self,
        code: &str,
        lang: Language,
    ) -> Result<String, ServiceError> {
        // For now, CST will be similar to AST but we'll include more detail
        let ast_grep = AstGrep::new(code, lang);
        let root = ast_grep.root();

        Ok(Self::format_node_detailed(root, 0))
    }

    /// Format a node with simple information.
    fn format_node_simple(node: ast_grep_core::Node<StrDoc<Language>>, depth: usize) -> String {
        let indent = "  ".repeat(depth);
        let mut result = String::new();

        // Add node information
        result.push_str(&format!(
            "{}({})
",
            indent,
            node.kind()
        ));

        // Add children
        for child in node.children() {
            result.push_str(&Self::format_node_simple(child, depth + 1));
        }

        result
    }

    /// Format a node with detailed information including text.
    fn format_node_detailed(node: ast_grep_core::Node<StrDoc<Language>>, depth: usize) -> String {
        let indent = "  ".repeat(depth);
        let mut result = String::new();

        // Add node information
        result.push_str(&format!(
            "{}({})
",
            indent,
            node.kind()
        ));

        // Show text for leaf nodes
        if node.children().count() == 0 {
            let text = node.text();
            if !text.is_empty() {
                result.push_str(&format!(r#" "{}""#, text.replace('\n', "\\n")));
            }
        }
        result.push_str(")\n");

        // Add children
        for child in node.children() {
            result.push_str(&Self::format_node_detailed(child, depth + 1));
        }

        result
    }

    pub async fn search_files(
        &self,
        param: FileSearchParam,
    ) -> Result<FileSearchResult, ServiceError> {
        let mut all_matches: Vec<FileMatchResult> = Vec::new();
        let mut total_files_processed = 0;
        let mut next_cursor: Option<CursorResult> = None;

        let glob_set = Glob::new(&param.path_pattern)
            .map_err(ServiceError::Glob)?
            .compile_matcher();

        let lang = Language::from_str(&param.language)
            .map_err(|_| ServiceError::unsupported_language(&param.language))?;

        let walker = WalkDir::new(".").into_iter();

        for entry_result in walker {
            let entry = entry_result.map_err(ServiceError::WalkDir)?;
            let path = entry.path();

            if path.is_file() {
                total_files_processed += 1;

                if !glob_set.is_match(path.to_string_lossy().as_ref()) {
                    continue;
                }

                let file_size = fs::metadata(path)
                    .await
                    .map_err(|e| ServiceError::FileIoError {
                        message: e.to_string(),
                        path: path.to_string_lossy().into_owned(),
                    })?
                    .len();

                if file_size > param.max_file_size {
                    continue;
                }

                let content =
                    fs::read_to_string(path)
                        .await
                        .map_err(|e| ServiceError::FileIoError {
                            message: e.to_string(),
                            path: path.to_string_lossy().into_owned(),
                        })?;

                let file_matches = self.search_with_options(
                    &content,
                    &param.pattern,
                    lang,
                    MatchOptions::default()
                        .selector(param.selector.as_deref())
                        .context(param.context.as_deref())
                        .strictness(param.strictness),
                )?;

                if !file_matches.is_empty() {
                    let mut hasher = Sha256::new();
                    hasher.update(content.as_bytes());
                    let file_hash = format!("sha256:{}", hex::encode(hasher.finalize()));

                    all_matches.push(FileMatchResult {
                        file_path: path.to_string_lossy().into_owned(),
                        file_size_bytes: file_size,
                        matches: file_matches,
                        file_hash,
                    });

                    // Check overall matches count for pagination
                    let current_total_matches: usize =
                        all_matches.iter().map(|f| f.matches.len()).sum();
                    if current_total_matches >= param.max_results {
                        next_cursor = Some(CursorResult {
                            last_file_path: path.to_string_lossy().into_owned(),
                            is_complete: false,
                        });
                        break; // Stop searching if max_results reached
                    }
                }
            }
        }

        Ok(FileSearchResult {
            matches: all_matches,
            next_cursor,
            total_files_found: total_files_processed,
        })
    }
}
