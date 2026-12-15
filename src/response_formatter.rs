use crate::types::*;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json;

pub struct ResponseFormatter;

/// A count with its noun in the right number: `counted(1, "change", "changes")` is
/// "1 change", `counted(3, "change", "changes")` is "3 changes".
pub fn counted(count: usize, singular: &str, plural: &str) -> String {
    let noun = if count == 1 { singular } else { plural };
    format!("{count} {noun}")
}

impl ResponseFormatter {
    /// Create a formatted response with both JSON data and human-readable text
    pub fn create_formatted_response<T>(
        result: &T,
        summary: String,
    ) -> Result<CallToolResult, Box<dyn std::error::Error + Send + Sync>>
    where
        T: serde::Serialize,
    {
        let json_value = serde_json::to_value(result)?;

        let contents = vec![ContentBlock::text(summary), ContentBlock::json(json_value)?];

        Ok(CallToolResult::success(contents))
    }

    /// Create a lightweight formatted response for large results (summary only)
    pub fn create_lightweight_response_for_file_search(
        result: &FileSearchResult,
        summary: String,
    ) -> Result<CallToolResult, Box<dyn std::error::Error + Send + Sync>> {
        // For large results, only return the summary to avoid token limits
        // Include minimal JSON data with cursor information for pagination
        let mut minimal_json = serde_json::json!({
            "summary": "Full JSON omitted because of its size; use a smaller max_results or page with next_cursor",
            "total_files_found": result.total_files_found,
            "files_in_response": result.matches.len(),
            "has_more": result.next_cursor.as_ref().is_some_and(|c| !c.is_complete)
        });

        if let Some(cursor) = &result.next_cursor {
            minimal_json["next_cursor"] = serde_json::json!({
                "last_file_path": cursor.last_file_path,
                "is_complete": cursor.is_complete
            });
        }

        let contents = vec![
            ContentBlock::text(summary),
            ContentBlock::json(minimal_json)?,
        ];

        Ok(CallToolResult::success(contents))
    }

    /// Create a lightweight formatted response for large results (summary only)
    pub fn create_lightweight_response<T>(
        _result: &T,
        summary: String,
    ) -> Result<CallToolResult, Box<dyn std::error::Error + Send + Sync>>
    where
        T: serde::Serialize,
    {
        // For large results, only return the summary to avoid token limits
        // Include minimal JSON data for pagination cursors
        let minimal_json = serde_json::json!({
            "summary": "Full JSON omitted because of its size; use a smaller max_results or page with next_cursor",
            "has_more": true
        });

        let contents = vec![
            ContentBlock::text(summary),
            ContentBlock::json(minimal_json)?,
        ];

        Ok(CallToolResult::success(contents))
    }

    /// Format a file search result with a readable summary
    pub fn format_file_search_result(result: &FileSearchResult) -> String {
        let total_matches: usize = result.matches.iter().map(|f| f.matches.len()).sum();

        if result.total_files_found == 0 {
            return "🔍 **No files found**\n\nNo files matched `path_pattern`. Pass a file path, a directory, or a glob such as `src/**/*.rs`; it resolves against the server's root directory.".to_string();
        }
        if result.matches.is_empty() {
            return format!(
                "🔍 **No matches found**\n\nSearched {} and found no match.{}",
                counted(result.total_files_found, "file", "files"),
                Self::more_files_note(result.next_cursor.as_ref()).unwrap_or_else(|| {
                    " Run generate_ast on a sample of the target code to see how it parses."
                        .to_string()
                })
            );
        }

        let mut summary = format!(
            "🔍 **Search Results**\n\n📁 **Files**: {}\n🎯 **Matches**: {} in total\n",
            counted(result.matches.len(), "file", "files"),
            counted(total_matches, "match", "matches")
        );

        // Add file details
        for (i, file_match) in result.matches.iter().enumerate() {
            summary.push_str(&format!(
                "\n📄 **File {}**: `{}`\n",
                i + 1,
                file_match.file_path
            ));

            if file_match.matches.is_empty() {
                summary.push_str("   ❌ No matches in this file\n");
            } else {
                summary.push_str(&format!(
                    "   ✅ {} found:\n",
                    counted(file_match.matches.len(), "match", "matches")
                ));

                // Show first few matches
                for (j, match_result) in file_match.matches.iter().take(3).enumerate() {
                    summary.push_str(&format!(
                        "   {}. **Line {}-{}**: `{}`\n",
                        j + 1,
                        match_result.start_line,
                        match_result.end_line,
                        match_result.text.trim()
                    ));
                }

                if file_match.matches.len() > 3 {
                    summary.push_str(&format!(
                        "   ... and {} more\n",
                        counted(file_match.matches.len() - 3, "match", "matches")
                    ));
                }
            }
        }

        // Add pagination info
        if let Some(cursor) = &result.next_cursor {
            if !cursor.is_complete {
                summary.push_str(&format!(
                    "\n📄 **More results available.** Call again with:\n```json\n{{\n  \"cursor\": {{\n    \"last_file_path\": \"{}\",\n    \"is_complete\": false\n  }}\n}}\n```",
                    cursor.last_file_path
                ));
            } else {
                summary.push_str("\n✅ **Search complete**: no more results");
            }
        }

        summary
    }

    /// Format a search result with a readable summary
    pub fn format_search_result(result: &SearchResult) -> String {
        if result.matches.is_empty() {
            return "🔍 **No matches found**\n\nThe pattern matched nothing in the code you passed in. Run generate_ast on that code to see how it parses.".to_string();
        }

        let mut summary = format!(
            "🔍 **Search Results**\n\n🎯 **Matches**: {} found\n",
            result.matches.len()
        );

        for (i, match_result) in result.matches.iter().enumerate() {
            summary.push_str(&format!(
                "\n{}. **Line {}-{}** (Col {}-{}):\n```\n{}\n```\n",
                i + 1,
                match_result.start_line,
                match_result.end_line,
                match_result.start_col,
                match_result.end_col,
                match_result.text.trim()
            ));

            // Show captured variables if any
            if !match_result.vars.is_empty() {
                summary.push_str("   **Variables captured**:\n");
                for (var, value) in &match_result.vars {
                    summary.push_str(&format!("   - `{var}` = `{value}`\n"));
                }
            }
        }

        summary
    }

    /// Format a replace result with a readable summary
    pub fn format_replace_result(result: &ReplaceResult) -> String {
        if result.changes.is_empty() {
            return "🔄 **No changes made**\n\nThe pattern matched nothing in the code you passed in. Run generate_ast on that code to see how it parses.".to_string();
        }

        let mut summary = format!(
            "🔄 **Replace Results**\n\n✅ **Changes**: {} made\n",
            counted(result.changes.len(), "replacement", "replacements")
        );

        for (i, change) in result.changes.iter().enumerate() {
            summary.push_str(&format!(
                "\n{}. **Line {}-{}**:\n",
                i + 1,
                change.start_line,
                change.end_line
            ));
            summary.push_str(&format!("   **Before**: `{}`\n", change.old_text.trim()));
            summary.push_str(&format!("   **After**: `{}`\n", change.new_text.trim()));
        }

        summary
    }

    /// When a page ends before every file was examined, say so and give the cursor.
    fn more_files_note(cursor: Option<&CursorResult>) -> Option<String> {
        let cursor = cursor.filter(|c| !c.is_complete)?;
        Some(format!(
            "\n\n📄 **More files remain.** This call stopped at the max_results limit; call again with:\n```json\n{{\n  \"cursor\": {{\n    \"last_file_path\": \"{}\",\n    \"is_complete\": false\n  }}\n}}\n```",
            cursor.last_file_path
        ))
    }

    /// Format a file replace result with a readable summary
    /// `links` says whether the response also carries one resource link per previewed file.
    pub fn format_file_replace_result(result: &FileReplaceResult, links: bool) -> String {
        if result.total_changes == 0 {
            return format!(
                "🔄 **No changes made**\n\nThe pattern matched nothing in the {} examined.{}",
                counted(result.total_files_found, "file", "files"),
                Self::more_files_note(result.next_cursor.as_ref()).unwrap_or_else(|| {
                    " Run generate_ast on a sample of the target code to see how it parses."
                        .to_string()
                })
            );
        }

        let skipped = result.skipped_files.len();
        let counts = if skipped > 0 {
            let files = result.files_with_changes;
            let in_preview = files.saturating_sub(skipped);
            let total = result.total_changes;
            format!(
                "📁 **Files that would change**: {files} ({in_preview} in the preview, {skipped} skipped)\n✅ **Total changes**: {total} (including the skipped files)\n"
            )
        } else {
            let files = result.files_with_changes;
            let total = result.total_changes;
            format!("📁 **Files that would change**: {files}\n✅ **Total changes**: {total}\n")
        };

        let mut summary = match (&result.preview_id, result.dry_run) {
            (Some(id), true) if links => format!(
                "🔄 **File Replace Preview** (dry run, nothing written)\n\n{counts}\nPreview `{id}`: read each linked resource for that file's diff. To apply exactly this preview, call again with `preview_id: \"{id}\"`. Files are numbered from 0, as in the resource URIs.\n"
            ),
            (Some(id), true) => format!(
                "🔄 **File Replace Preview** (dry run, nothing written)\n\n{counts}\nPreview `{id}`: if your client supports resources, read file n's diff at `ast-grep://preview/{id}/{{n}}` with resources/read (n counts from 0); otherwise use the inline samples. To apply exactly this preview, call again with `preview_id: \"{id}\"`.\n"
            ),
            (None, true) => format!(
                "🔄 **File Replace Preview** (dry run, nothing written)\n\n{counts}\nCall again with `dry_run: false` to apply.\n"
            ),
            (Some(id), false) => format!(
                "🔄 **File Replace Results**\n\nApplied preview `{id}`.\n\n📁 **Files modified**: {}\n✅ **Total changes**: {}\n",
                result.files_with_changes, result.total_changes
            ),
            (None, false) => format!(
                "🔄 **File Replace Results**\n\n📁 **Files modified**: {}\n✅ **Total changes**: {}\n",
                result.files_with_changes, result.total_changes
            ),
        };
        if result.stopped_at_size_limit {
            summary.push_str("\nThis page stopped at the 16 MiB preview limit; pass `next_cursor` as `cursor` for the rest.\n");
        }
        for skipped_file in &result.skipped_files {
            let SkippedFile {
                file_path,
                stored_bytes,
            } = skipped_file;
            summary.push_str(&format!(
                "\n{file_path} was too large to preview ({stored_bytes} bytes); rewrite it with `dry_run: false` and `path_pattern` set to that file, or edit it directly.\n"
            ));
        }

        // Check if we're in summary mode (only summary_results populated)
        if !result.summary_results.is_empty() && result.file_results.is_empty() {
            if result.preview_id.is_none() {
                summary.push_str("\n📊 **Summary mode**: counts only, no individual changes");
            }

            // Files count from 0, like the resource URIs of a preview. A skipped file has
            // no preview resource and takes no number.
            let mut next_number = 0;
            for summary_result in result.summary_results.iter().take(5) {
                let skipped_file = result
                    .skipped_files
                    .iter()
                    .any(|skipped| skipped.file_path == summary_result.file_path);
                let label = if skipped_file {
                    "Not previewed".to_string()
                } else {
                    next_number += 1;
                    format!("File {}", next_number - 1)
                };
                if summary_result.total_changes == 0 {
                    continue;
                }
                let changes = counted(summary_result.total_changes, "change", "changes");
                let on_lines = match summary_result.lines_changed {
                    0 => String::new(),
                    lines => format!(" on {}", counted(lines, "line", "lines")),
                };
                summary.push_str(&format!(
                    "\n📄 **{label}**: `{}`\n   ✅ {changes}{on_lines}\n",
                    summary_result.file_path,
                ));
            }

            if result.summary_results.len() > 5 {
                summary.push_str(&format!(
                    "\n... and {} more",
                    counted(result.summary_results.len() - 5, "file", "files")
                ));
            }

            return summary;
        }

        // Show file details
        for (i, file_result) in result.file_results.iter().take(5).enumerate() {
            if file_result.total_changes == 0 {
                continue;
            }

            summary.push_str(&format!("\n📄 **File {i}**: `{}`\n", file_result.file_path));
            summary.push_str(&format!(
                "   ✅ {} made:\n",
                counted(file_result.total_changes, "change", "changes")
            ));

            // Show first few changes
            for (j, change) in file_result.changes.iter().take(2).enumerate() {
                summary.push_str(&format!(
                    "   {}. **Line {}**: `{}` → `{}`\n",
                    j + 1,
                    change.start_line,
                    change.old_text.trim(),
                    change.new_text.trim()
                ));
            }

            if file_result.changes.len() > 2 {
                summary.push_str(&format!(
                    "   ... and {} more\n",
                    counted(file_result.changes.len() - 2, "change", "changes")
                ));
            }
        }

        if result.file_results.len() > 5 {
            summary.push_str(&format!(
                "\n... and {} modified",
                counted(result.file_results.len() - 5, "more file", "more files")
            ));
        }

        summary
    }

    /// Format a list languages result with a readable summary
    pub fn format_list_languages_result(result: &ListLanguagesResult) -> String {
        format!(
            "🔤 **Supported Languages**\n\n📝 **Total**: {} supported\n\n**Languages**:\n{}",
            counted(result.languages.len(), "language", "languages"),
            result
                .languages
                .iter()
                .enumerate()
                .map(|(i, lang)| format!("{}. `{}`", i + 1, lang))
                .collect::<Vec<_>>()
                .join("\n")
        )
    }

    /// Format a generate AST result with a readable summary
    pub fn format_generate_ast_result(result: &GenerateAstResult) -> String {
        let mut summary = format!(
            "🌳 **AST Generation Results**\n\n📝 **Language**: {}\n📏 **Code length**: {}\n🏷️ **Node types**: {} available\n",
            result.language,
            counted(result.code_length, "character", "characters"),
            result.node_kinds.len()
        );

        summary.push_str("\n**Available Node Types**:\n");
        for (i, kind) in result.node_kinds.iter().take(10).enumerate() {
            summary.push_str(&format!("{}. `{}`\n", i + 1, kind));
        }

        if result.node_kinds.len() > 10 {
            summary.push_str(&format!(
                "... and {}\n",
                counted(
                    result.node_kinds.len() - 10,
                    "more node type",
                    "more node types"
                )
            ));
        }

        summary.push_str(&format!("\n**AST Structure**:\n```\n{}\n```", result.ast));

        summary
    }

    /// Format rule validation result with a readable summary
    pub fn format_rule_validate_result(result: &crate::rules::RuleValidateResult) -> String {
        if result.valid {
            let mut summary =
                "✅ **Rule Validation Successful**\n\n🎯 The rule is valid and ready to use."
                    .to_string();

            if let Some(test_results) = &result.test_results {
                summary.push_str(&format!(
                    "\n\n🧪 **Test Results**:\n📊 **Matches found**: {}\n",
                    test_results.matches_found
                ));

                if !test_results.sample_matches.is_empty() {
                    summary.push_str("\n**Sample matches**:\n");
                    for (i, sample) in test_results.sample_matches.iter().take(3).enumerate() {
                        summary.push_str(&format!("{}. `{}`\n", i + 1, sample.trim()));
                    }
                }
            }

            summary
        } else {
            let mut summary =
                "❌ **Rule Validation Failed**\n\n🚨 The rule has errors:\n\n".to_string();

            for (i, error) in result.errors.iter().enumerate() {
                summary.push_str(&format!("{}. {}\n", i + 1, error));
            }

            summary.push_str(
                "\n💡 **Tip**: Check the rule syntax and add every required field (id, language, rule).",
            );
            summary
        }
    }

    /// Format rule management results (create, list, get, delete)
    pub fn format_rule_management_result(operation: &str, success: bool, details: &str) -> String {
        let emoji = if success { "✅" } else { "❌" };
        let status = if success { "Successful" } else { "Failed" };

        format!(
            "{} **Rule {} {}**\n\n{}",
            emoji,
            operation.to_title_case(),
            status,
            details
        )
    }
}

// Helper trait to convert strings to title case
trait ToTitleCase {
    fn to_title_case(&self) -> String;
}

impl ToTitleCase for str {
    fn to_title_case(&self) -> String {
        let mut result = String::new();
        let mut capitalize_next = true;

        for ch in self.chars() {
            if ch.is_alphabetic() {
                if capitalize_next {
                    result.push(ch.to_uppercase().next().unwrap_or(ch));
                    capitalize_next = false;
                } else {
                    result.push(ch.to_lowercase().next().unwrap_or(ch));
                }
            } else {
                result.push(ch);
                capitalize_next = ch.is_whitespace() || ch == '_' || ch == '-';
            }
        }

        result
    }
}
