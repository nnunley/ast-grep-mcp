//! # Tool Router Module
//!
//! Handles routing of MCP tool calls to appropriate service methods.
//! This module extracts the tool routing logic from the main service
//! to improve modularity and maintainability.

use crate::ast_grep_service::AstGrepService;
use crate::response_formatter::{ResponseFormatter, counted};
use crate::rules::*;
use crate::types::*;

use crate::preview::file_uri;
use rmcp::model::{CallToolRequestParams, CallToolResult, ContentBlock, ErrorData, Resource};
use serde::de::DeserializeOwned;
use std::borrow::Cow;

/// Routes tool calls to appropriate service methods
pub struct ToolRouter;

impl ToolRouter {
    /// Helper function to parse request parameters
    fn parse_params<T: DeserializeOwned>(request: &CallToolRequestParams) -> Result<T, ErrorData> {
        serde_json::from_value(serde_json::Value::Object(
            request.arguments.clone().unwrap_or_default(),
        ))
        .map_err(|e| ErrorData::invalid_params(Cow::Owned(e.to_string()), None))
    }

    /// Helper function to create JSON response
    fn create_json_response<T: serde::Serialize>(result: T) -> Result<CallToolResult, ErrorData> {
        let json_value = serde_json::to_value(&result)
            .map_err(|e| ErrorData::internal_error(Cow::Owned(e.to_string()), None))?;
        Ok(CallToolResult::success(vec![ContentBlock::json(
            json_value,
        )?]))
    }

    /// Helper function to create formatted response
    fn create_formatted_response<T: serde::Serialize>(
        result: &T,
        summary: String,
    ) -> Result<CallToolResult, ErrorData> {
        ResponseFormatter::create_formatted_response(result, summary)
            .map_err(|e| ErrorData::internal_error(Cow::Owned(e.to_string()), None))
    }

    /// Formatted replace response, plus one resource link per file of a dry run's stored
    /// preview when `links_supported` (resource links need protocol 2025-06-18 or later).
    fn replace_response(
        service: &AstGrepService,
        result: &FileReplaceResult,
        links_supported: bool,
    ) -> Result<CallToolResult, ErrorData> {
        let summary = ResponseFormatter::format_file_replace_result(result, links_supported);
        let mut response = Self::create_formatted_response(result, summary)?;
        if links_supported
            && let Some(id) = result.preview_id.as_deref().filter(|_| result.dry_run)
            && let Some(preview) = service.previews().get(id)
        {
            for (n, file) in preview.files.iter().enumerate() {
                response.content.push(ContentBlock::resource_link(
                    Resource::new(file_uri(id, n), file.path.clone())
                        .with_description(counted(file.changes, "change", "changes"))
                        .with_mime_type("text/x-diff"),
                ));
            }
        }
        Ok(response)
    }

    /// Route a tool call to the appropriate service method
    pub async fn route_tool_call(
        service: &AstGrepService,
        request: CallToolRequestParams,
        links_supported: bool,
    ) -> Result<CallToolResult, ErrorData> {
        match request.name.as_ref() {
            // Search operations
            "search" => Self::handle_search(service, request).await,
            "file_search" => Self::handle_file_search(service, request).await,

            // Replace operations
            "replace" => Self::handle_replace(service, request).await,
            "file_replace" => Self::handle_file_replace(service, request, links_supported).await,

            // Rule operations
            "rule_search" => Self::handle_rule_search(service, request).await,
            "rule_replace" => Self::handle_rule_replace(service, request, links_supported).await,
            "create_rule" => Self::handle_create_rule(service, request).await,
            "get_rule" => Self::handle_get_rule(service, request).await,
            "list_rules" => Self::handle_list_rules(service, request).await,
            "delete_rule" => Self::handle_delete_rule(service, request).await,
            // `validate_rule` is the advertised name; `rule_validate` is kept for older callers.
            "validate_rule" | "rule_validate" => Self::handle_rule_validate(service, request).await,

            // Utility operations
            "generate_ast" => Self::handle_generate_ast(service, request).await,
            "list_languages" => Self::handle_list_languages(service, request).await,

            // Learning operations
            "validate_pattern" => Self::handle_validate_pattern(service, request).await,
            "explore_patterns" => Self::handle_explore_patterns(service, request).await,

            // Refactoring operations
            "analyze_refactoring" => Self::handle_analyze_refactoring(service, request).await,
            "extract_function" => Self::handle_extract_function(service, request).await,
            "refactor" => Self::handle_refactor(service, request).await,
            "validate_refactoring" => Self::handle_validate_refactoring(service, request).await,
            "list_refactorings" => Self::handle_list_refactorings(service, request).await,
            "get_refactoring_info" => Self::handle_get_refactoring_info(service, request).await,

            other => Err(ErrorData::invalid_params(
                format!("Unknown tool `{other}`"),
                None,
            )),
        }
    }

    // Search operations
    async fn handle_search(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: SearchParam = Self::parse_params(&request)?;

        // Error handling for common LLM misuse patterns
        if param.code.is_empty() {
            return Err(ErrorData::invalid_params(
                Cow::Borrowed(
                    "The 'search' tool requires the 'code' parameter. To search files, use the 'file_search' tool with a 'path_pattern'.",
                ),
                None,
            ));
        }
        // Although SearchParam does not have path_pattern, an LLM might mistakenly pass it.
        // We check raw arguments to provide a more helpful error.
        if let Some(args) = &request.arguments
            && args.contains_key("path_pattern")
        {
            return Err(ErrorData::invalid_params(
                Cow::Borrowed(
                    "The 'search' tool works on code snippets and takes no 'path_pattern'. To search files, use the 'file_search' tool.",
                ),
                None,
            ));
        }

        let result = service.search(param).await.map_err(ErrorData::from)?;
        let summary = ResponseFormatter::format_search_result(&result);
        Self::create_formatted_response(&result, summary)
    }

    async fn handle_file_search(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: FileSearchParam = Self::parse_params(&request)?;

        // Error handling for common LLM misuse patterns
        if param.path_pattern.is_empty() {
            return Err(ErrorData::invalid_params(
                Cow::Borrowed(
                    "The 'file_search' tool requires the 'path_pattern' parameter. To search a code snippet, use the 'search' tool with a 'code' parameter.",
                ),
                None,
            ));
        }
        // Although FileSearchParam does not have code, an LLM might mistakenly pass it.
        // We check raw arguments to provide a more helpful error.
        if let Some(args) = &request.arguments
            && args.contains_key("code")
        {
            return Err(ErrorData::invalid_params(
                Cow::Borrowed(
                    "The 'file_search' tool works on files and takes no 'code' parameter. To search a code snippet, use the 'search' tool.",
                ),
                None,
            ));
        }

        let result = service.file_search(param).await.map_err(ErrorData::from)?;
        let summary = ResponseFormatter::format_file_search_result(&result);
        Self::create_formatted_response(&result, summary)
    }

    // Replace operations
    async fn handle_replace(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: ReplaceParam = Self::parse_params(&request)?;

        // Error handling for common LLM misuse patterns
        if param.code.is_empty() {
            return Err(ErrorData::invalid_params(
                Cow::Borrowed(
                    "The 'replace' tool requires the 'code' parameter. To replace in files, use the 'file_replace' tool with a 'path_pattern'.",
                ),
                None,
            ));
        }
        if let Some(args) = &request.arguments
            && args.contains_key("path_pattern")
        {
            return Err(ErrorData::invalid_params(
                Cow::Borrowed(
                    "The 'replace' tool works on code snippets and takes no 'path_pattern'. To replace in files, use the 'file_replace' tool.",
                ),
                None,
            ));
        }

        let result = service.replace(param).await.map_err(ErrorData::from)?;
        let summary = ResponseFormatter::format_replace_result(&result);
        Self::create_formatted_response(&result, summary)
    }

    /// `dry_run` defaults to true, so only an explicit `"dry_run": true` next to a
    /// `preview_id` is a contradiction the service cannot see.
    fn reject_dry_run_apply(request: &CallToolRequestParams) -> Result<(), ErrorData> {
        let Some(args) = &request.arguments else {
            return Ok(());
        };
        if args.contains_key("preview_id")
            && args.get("dry_run").and_then(|v| v.as_bool()) == Some(true)
        {
            return Err(ErrorData::invalid_params(
                Cow::Borrowed(
                    "preview_id applies a stored preview; omit dry_run or set it to false",
                ),
                None,
            ));
        }
        Ok(())
    }

    async fn handle_file_replace(
        service: &AstGrepService,
        request: CallToolRequestParams,
        links_supported: bool,
    ) -> Result<CallToolResult, ErrorData> {
        let param: FileReplaceParam = Self::parse_params(&request)?;
        Self::reject_dry_run_apply(&request)?;

        // Error handling for common LLM misuse patterns
        if param.preview_id.is_none() && param.path_pattern.is_empty() {
            return Err(ErrorData::invalid_params(
                Cow::Borrowed(
                    "The 'file_replace' tool requires the 'path_pattern' parameter. To replace in a code snippet, use the 'replace' tool with a 'code' parameter.",
                ),
                None,
            ));
        }
        if param.preview_id.is_none() {
            let has_replacement = request
                .arguments
                .as_ref()
                .is_some_and(|args| args.contains_key("replacement"));
            let missing = [
                ("pattern", param.pattern.is_empty()),
                ("language", param.language.is_empty()),
                ("replacement", !has_replacement),
            ];
            if let Some((field, _)) = missing.iter().find(|(_, absent)| *absent) {
                return Err(ErrorData::invalid_params(
                    Cow::Owned(format!(
                        "file_replace requires {field} unless preview_id is given"
                    )),
                    None,
                ));
            }
        }
        if let Some(args) = &request.arguments
            && args.contains_key("code")
        {
            return Err(ErrorData::invalid_params(
                Cow::Borrowed(
                    "The 'file_replace' tool works on files and takes no 'code' parameter. To replace in a code snippet, use the 'replace' tool.",
                ),
                None,
            ));
        }

        let result = service.file_replace(param).await.map_err(ErrorData::from)?;
        Self::replace_response(service, &result, links_supported)
    }

    // Rule operations
    async fn handle_rule_search(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: RuleSearchParam = Self::parse_params(&request)?;
        let result = service.rule_search(param).await.map_err(ErrorData::from)?;
        let summary = ResponseFormatter::format_file_search_result(&result);
        Self::create_formatted_response(&result, summary)
    }

    async fn handle_rule_replace(
        service: &AstGrepService,
        request: CallToolRequestParams,
        links_supported: bool,
    ) -> Result<CallToolResult, ErrorData> {
        let param: RuleReplaceParam = Self::parse_params(&request)?;
        Self::reject_dry_run_apply(&request)?;
        if param.preview_id.is_none() && param.rule_config.is_empty() {
            return Err(ErrorData::invalid_params(
                Cow::Borrowed("rule_replace requires rule_config unless preview_id is given"),
                None,
            ));
        }
        let result = service.rule_replace(param).await.map_err(ErrorData::from)?;
        Self::replace_response(service, &result, links_supported)
    }

    async fn handle_create_rule(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: CreateRuleParam = Self::parse_params(&request)?;
        let result = service.create_rule(param).await.map_err(ErrorData::from)?;
        Self::create_json_response(result)
    }

    async fn handle_get_rule(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: GetRuleParam = Self::parse_params(&request)?;
        let result = service.get_rule(param).await.map_err(ErrorData::from)?;
        Self::create_json_response(result)
    }

    async fn handle_list_rules(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: ListRulesParam = Self::parse_params(&request)?;
        let result = service.list_rules(param).await.map_err(ErrorData::from)?;
        Self::create_json_response(result)
    }

    async fn handle_delete_rule(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: DeleteRuleParam = Self::parse_params(&request)?;
        let result = service.delete_rule(param).await.map_err(ErrorData::from)?;
        Self::create_json_response(result)
    }

    async fn handle_rule_validate(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: RuleValidateParam = Self::parse_params(&request)?;
        let result = service
            .validate_rule(param)
            .await
            .map_err(ErrorData::from)?;
        Self::create_json_response(result)
    }

    // Debug operations
    async fn handle_generate_ast(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: GenerateAstParam = Self::parse_params(&request)?;
        let result = service.generate_ast(param).await.map_err(ErrorData::from)?;
        let summary = ResponseFormatter::format_generate_ast_result(&result);
        Self::create_formatted_response(&result, summary)
    }

    // Utility operations

    async fn handle_list_languages(
        service: &AstGrepService,
        _request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param = ListLanguagesParam {};
        let result = service
            .list_languages(param)
            .await
            .map_err(ErrorData::from)?;
        Self::create_json_response(result)
    }

    // Learning operations
    async fn handle_validate_pattern(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: crate::learning::ValidatePatternParam = Self::parse_params(&request)?;
        let result = service
            .validate_pattern(param)
            .await
            .map_err(ErrorData::from)?;
        let summary = format!(
            "Pattern validation {}. Complexity: {:.2}, Compatible languages: {}",
            if result.is_valid { "passed" } else { "failed" },
            result.analysis.complexity_score,
            result.analysis.language_compatibility.join(", ")
        );
        Self::create_formatted_response(&result, summary)
    }

    async fn handle_explore_patterns(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: crate::learning::ExplorePatternParam = Self::parse_params(&request)?;
        let result = service
            .explore_patterns(param)
            .await
            .map_err(ErrorData::from)?;
        let summary = format!(
            "Found {} of {} available. Learning path: {}",
            counted(result.patterns.len(), "pattern", "patterns"),
            result.total_available,
            counted(result.learning_path.len(), "step", "steps")
        );
        Self::create_formatted_response(&result, summary)
    }

    // Refactoring operations
    async fn handle_analyze_refactoring(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: AnalyzeRefactoringParam = Self::parse_params(&request)?;
        let result = service
            .analyze_refactoring(param)
            .await
            .map_err(ErrorData::from)?;

        let summary = format!(
            "Refactoring analysis found {}, {} and {}. {} function.",
            counted(
                result.external_reads.len(),
                "external read",
                "external reads"
            ),
            counted(
                result.external_writes.len(),
                "external write",
                "external writes"
            ),
            counted(result.side_effects.len(), "side effect", "side effects"),
            if result.suggested_signature.is_pure {
                "Pure"
            } else {
                "Impure"
            }
        );

        Self::create_formatted_response(&result, summary)
    }

    async fn handle_extract_function(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: ExtractFunctionParam = Self::parse_params(&request)?;
        let result = service
            .extract_function(param)
            .await
            .map_err(ErrorData::from)?;

        let summary = format!(
            "Function extraction {}: {}, {}. Generated {} function '{}'.",
            if result.success {
                "succeeded"
            } else {
                "failed"
            },
            counted(
                result.analysis.external_reads.len(),
                "external parameter",
                "external parameters"
            ),
            counted(
                result.analysis.side_effects.len(),
                "side effect",
                "side effects"
            ),
            if result.analysis.suggested_signature.is_pure {
                "pure"
            } else {
                "impure"
            },
            result.analysis.suggested_signature.name,
        );

        Self::create_formatted_response(&result, summary)
    }

    async fn handle_refactor(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: crate::refactoring::RefactoringRequest = Self::parse_params(&request)?;
        let result = service.refactor(param).await.map_err(ErrorData::from)?;
        let summary = format!(
            "Refactoring {}: {} in {}{}",
            if result.applied { "applied" } else { "preview" },
            counted(result.matches_found, "match", "matches"),
            counted(result.files_affected.len(), "file", "files"),
            if let Some(ref preview) = result.changes_preview {
                format!(
                    " ({} affected)",
                    counted(preview.total_lines_affected, "line", "lines")
                )
            } else {
                String::new()
            }
        );
        Self::create_formatted_response(&result, summary)
    }

    async fn handle_validate_refactoring(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        let param: crate::refactoring::ValidateRefactoringRequest = Self::parse_params(&request)?;
        let result = service
            .validate_refactoring(param)
            .await
            .map_err(ErrorData::from)?;
        let summary = format!(
            "Refactoring validation {}: {} found",
            if result.is_valid { "passed" } else { "failed" },
            counted(result.matches.len(), "match", "matches")
        );
        Self::create_formatted_response(&result, summary)
    }

    async fn handle_list_refactorings(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        // Parse optional filter parameters
        let filters: Option<serde_json::Map<String, serde_json::Value>> = request.arguments.clone();

        let result = service
            .list_refactorings(filters)
            .await
            .map_err(ErrorData::from)?;
        Self::create_json_response(result)
    }

    async fn handle_get_refactoring_info(
        service: &AstGrepService,
        request: CallToolRequestParams,
    ) -> Result<CallToolResult, ErrorData> {
        #[derive(serde::Deserialize)]
        struct GetRefactoringInfoParam {
            refactoring_id: String,
        }
        let param: GetRefactoringInfoParam = Self::parse_params(&request)?;
        let result = service
            .get_refactoring_info(&param.refactoring_id)
            .await
            .map_err(ErrorData::from)?;
        Self::create_json_response(result)
    }
}
