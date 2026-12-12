use crate::rules::{RuleValidateParam, validate_rule};
use crate::types::*;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ContentBlock, ErrorData, ListToolsResult, Tool,
};
use serde_json;
use std::borrow::Cow;
use std::sync::Arc;

pub struct ToolService;

fn tool(name: &'static str, description: &'static str, schema: serde_json::Value) -> Tool {
    Tool::new(name, description, Arc::new(rmcp::model::object(schema)))
}

impl ToolService {
    pub fn list_tools() -> ListToolsResult {
        ListToolsResult::with_all_items(vec![
            tool(
                "file_search",
                "Find code in files by syntax structure rather than text. Use this instead of text search when the match depends on code shape: every call to a function whatever its arguments, a declaration form, a usage to migrate. The pattern is code with holes: $NAME matches exactly one node, $$$NAME matches zero or more (arguments, parameters, statements). Examples: 'console.log($$$ARGS)', 'function $NAME($$$PARAMS) { $$$BODY }'. A pattern must parse as one syntax node; if it does not, the error says how to wrap it and use selector. Code inside a macro call (Rust assert_eq!, vec!) is matched only by a pattern that includes the macro call. Returns matches per file with line and column positions and the captured variables.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "path_pattern": { "type": "string", "description": "A file path, a directory (searched recursively), or a glob such as 'src/**/*.{ts,tsx}', relative to the project root" },
                        "pattern": { "type": "string", "description": "Code to match, with $NAME for one node and $$$NAME for zero or more nodes" },
                        "language": { "type": "string", "description": "Language of the target files (javascript, typescript, tsx, python, rust, go, java, ...; list_languages gives all names)" },
                        "max_results": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20, "description": "Maximum number of files examined per call. When more remain, the result has a next_cursor to pass back as cursor" },
                        "max_file_size": { "type": "integer", "minimum": 1024, "maximum": 1073741824, "description": "Skip files larger than this many bytes" },
                        "cursor": {
                            "type": "object",
                            "description": "The next_cursor from the previous call, to continue where it stopped",
                            "properties": {
                                "last_file_path": { "type": "string" },
                                "is_complete": { "type": "boolean" }
                            },
                            "required": ["last_file_path", "is_complete"]
                        },
                        "strictness": { "type": "string", "enum": ["cst", "smart", "ast", "relaxed", "signature"], "description": "How closely code must follow the pattern. smart (default) skips unnamed nodes (punctuation such as a trailing comma) and comments in the code; cst requires every node, including punctuation and comments; ast skips unnamed nodes but not comments; relaxed skips unnamed nodes and comments; signature is like relaxed and also ignores identifier and literal text, comparing node kinds only. When rewriting, levels other than smart and cst can leave trailing punctuation from the match in place (an ast-grep limitation), so preview first" },
                        "selector": { "type": "string", "description": "Node kind to match inside the pattern, for code that does not parse alone. Example: pattern 'class A { foo() { $$$ } }' with selector 'method_definition' matches the method. generate_ast shows node kinds" },
                        "context": { "type": "string", "description": "Surrounding code to parse the fragment in, used in place of pattern when selector is set. Has no effect without selector" },
                        "context_before": { "type": "integer", "minimum": 0, "description": "Lines of source to include before each match" },
                        "context_after": { "type": "integer", "minimum": 0, "description": "Lines of source to include after each match" },
                        "context_lines": { "type": "integer", "minimum": 0, "description": "Lines of source to include before and after each match (like grep -C)" }
                    },
                    "required": ["path_pattern", "pattern", "language"]
                }),
            ),
            tool(
                "file_replace",
                "Rewrite code in files by syntax structure. Variables captured in the pattern are reused in the replacement, for example pattern 'console.log($$$ARGS)' with replacement 'logger.debug($$$ARGS)'. By default this is a preview: nothing is written, the result links one diff resource per file and carries a preview_id; call again with only that preview_id to apply exactly what you reviewed. Without preview_id, path_pattern, pattern, replacement and language are required. dry_run defaults to true and must not be true with preview_id. Pattern rules are the same as file_search.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "path_pattern": { "type": "string", "description": "A file path, a directory (processed recursively), or a glob such as 'src/**/*.{ts,tsx}', relative to the project root" },
                        "pattern": { "type": "string", "description": "Code to match, with $NAME for one node and $$$NAME for zero or more nodes" },
                        "replacement": { "type": "string", "description": "Code to put in place of each match; may use the variables captured by pattern" },
                        "language": { "type": "string", "description": "Language of the target files" },
                        "strictness": { "type": "string", "enum": ["cst", "smart", "ast", "relaxed", "signature"], "description": "How closely code must follow the pattern. smart (default) skips unnamed nodes (punctuation such as a trailing comma) and comments in the code; cst requires every node, including punctuation and comments; ast skips unnamed nodes but not comments; relaxed skips unnamed nodes and comments; signature is like relaxed and also ignores identifier and literal text, comparing node kinds only. When rewriting, levels other than smart and cst can leave trailing punctuation from the match in place (an ast-grep limitation), so preview first" },
                        "selector": { "type": "string", "description": "Node kind to match inside the pattern, for code that does not parse alone. generate_ast shows node kinds" },
                        "context": { "type": "string", "description": "Surrounding code to parse the fragment in, used in place of pattern when selector is set. Has no effect without selector" },
                        "max_results": { "type": "integer", "minimum": 1, "maximum": 10000, "description": "Maximum number of files processed per call. When more remain, the result has a next_cursor to pass back as cursor" },
                        "max_file_size": { "type": "integer", "minimum": 1024, "maximum": 1073741824, "description": "Skip files larger than this many bytes" },
                        "dry_run": { "type": "boolean", "default": true, "description": "true (default) previews the changes and stores the preview; false writes them to the files. Must not be true together with preview_id" },
                        "preview_id": { "type": "string", "description": "The preview_id from an earlier dry run. Applies exactly that stored preview, and fails if any file changed since. Pass it alone; do not combine it with other fields" },
                        "summary_only": { "type": "boolean", "default": false, "description": "Return change counts per file instead of every diff; use for large rewrites" },
                        "include_samples": { "type": "boolean", "default": false, "description": "With summary_only, include the first few changes per file" },
                        "max_samples": { "type": "integer", "default": 3, "minimum": 1, "maximum": 20, "description": "Number of sample changes per file when include_samples is set" },
                        "cursor": {
                            "type": "object",
                            "description": "The next_cursor from the previous call, to continue where it stopped",
                            "properties": {
                                "last_file_path": { "type": "string" },
                                "is_complete": { "type": "boolean" }
                            },
                            "required": ["last_file_path", "is_complete"]
                        }
                    },
                    "required": []
                }),
            ),
            tool(
                "search",
                "Run a pattern against a code string you pass in, without touching files. Use it to try a pattern on a small sample before file_search. Pattern rules are the same as file_search.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "code": { "type": "string", "description": "Source code to search in" },
                        "pattern": { "type": "string", "description": "Code to match, with $NAME for one node and $$$NAME for zero or more nodes" },
                        "language": { "type": "string", "description": "Language of the code (javascript, typescript, tsx, python, rust, go, java, ...)" },
                        "strictness": { "type": "string", "enum": ["cst", "smart", "ast", "relaxed", "signature"], "description": "How closely code must follow the pattern. smart (default) skips unnamed nodes (punctuation such as a trailing comma) and comments in the code; cst requires every node, including punctuation and comments; ast skips unnamed nodes but not comments; relaxed skips unnamed nodes and comments; signature is like relaxed and also ignores identifier and literal text, comparing node kinds only. When rewriting, levels other than smart and cst can leave trailing punctuation from the match in place (an ast-grep limitation), so preview first" },
                        "selector": { "type": "string", "description": "Node kind to match inside the pattern, for code that does not parse alone. generate_ast shows node kinds" },
                        "context": { "type": "string", "description": "Surrounding code to parse the fragment in, used in place of pattern when selector is set. Has no effect without selector" },
                        "context_before": { "type": "integer", "minimum": 0, "description": "Lines of source to include before each match" },
                        "context_after": { "type": "integer", "minimum": 0, "description": "Lines of source to include after each match" },
                        "context_lines": { "type": "integer", "minimum": 0, "description": "Lines of source to include before and after each match (like grep -C)" }
                    },
                    "required": ["code", "pattern", "language"]
                }),
            ),
            tool(
                "replace",
                "Apply a pattern and replacement to a code string you pass in and return the rewritten code, without touching files. Use it to try a rewrite on a small sample before file_replace.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "code": { "type": "string", "description": "Source code to rewrite" },
                        "pattern": { "type": "string", "description": "Code to match, with $NAME for one node and $$$NAME for zero or more nodes" },
                        "replacement": { "type": "string", "description": "Code to put in place of each match; may use the variables captured by pattern" },
                        "language": { "type": "string", "description": "Language of the code" },
                        "strictness": { "type": "string", "enum": ["cst", "smart", "ast", "relaxed", "signature"], "description": "How closely code must follow the pattern. smart (default) skips unnamed nodes (punctuation such as a trailing comma) and comments in the code; cst requires every node, including punctuation and comments; ast skips unnamed nodes but not comments; relaxed skips unnamed nodes and comments; signature is like relaxed and also ignores identifier and literal text, comparing node kinds only. When rewriting, levels other than smart and cst can leave trailing punctuation from the match in place (an ast-grep limitation), so preview first" },
                        "selector": { "type": "string", "description": "Node kind to match inside the pattern, for code that does not parse alone. generate_ast shows node kinds" },
                        "context": { "type": "string", "description": "Surrounding code to parse the fragment in, used in place of pattern when selector is set. Has no effect without selector" }
                    },
                    "required": ["code", "pattern", "replacement", "language"]
                }),
            ),
            tool(
                "list_languages",
                "List the language names accepted by the language parameter of the other tools.",
                serde_json::json!({ "type": "object", "properties": {} }),
            ),
            tool(
                "rule_search",
                "Search files with an ast-grep YAML rule. Use it when one pattern cannot express the condition: matching by node kind or regex, or combining patterns with inside, has, not, any and all. The rule needs id, language and rule fields. Check a new rule with validate_rule first.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "rule_config": { "type": "string", "description": "YAML rule configuration with id, language, rule (pattern/kind/regex), and optional constraints" },
                        "path_pattern": { "type": "string", "description": "A file path, a directory, or a glob relative to the project root. Omit to search every file under the project root" },
                        "max_results": { "type": "integer", "minimum": 1, "maximum": 10000, "description": "Maximum number of files processed per call" },
                        "max_file_size": { "type": "integer", "minimum": 1024, "maximum": 1073741824 },
                        "cursor": {
                            "type": "object",
                            "properties": {
                                "last_file_path": { "type": "string" },
                                "is_complete": { "type": "boolean" }
                            },
                            "required": ["last_file_path", "is_complete"]
                        }
                    },
                    "required": ["rule_config"]
                }),
            ),
            tool(
                "rule_replace",
                "Rewrite files with an ast-grep YAML rule that has a fix field. Use it when the match needs conditions a single pattern cannot express. The fix may use single-node variables ($NAME) captured by the rule, not $$$NAME. By default this is a preview: nothing is written, the result links one diff resource per file and carries a preview_id; call again with only that preview_id to apply exactly what you reviewed. Without preview_id, rule_config is required. dry_run defaults to true and must not be true with preview_id.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "rule_config": { "type": "string", "description": "YAML rule configuration with id, language, rule, and fix field for replacements" },
                        "path_pattern": { "type": "string", "description": "A file path, a directory, or a glob relative to the project root. Omit to process every file under the project root" },
                        "max_results": { "type": "integer", "minimum": 1, "maximum": 10000, "description": "Maximum number of files processed per call" },
                        "max_file_size": { "type": "integer", "minimum": 1024, "maximum": 1073741824 },
                        "dry_run": { "type": "boolean", "default": true, "description": "If true (default), only show preview and store it. If false, actually modify files. Must not be true together with preview_id" },
                        "preview_id": { "type": "string", "description": "The preview_id from an earlier dry run. Applies exactly that stored preview, and fails if any file changed since. Pass it alone; do not combine it with other fields" },
                        "summary_only": { "type": "boolean", "default": false, "description": "If true, only return summary statistics" },
                        "cursor": {
                            "type": "object",
                            "properties": {
                                "last_file_path": { "type": "string" },
                                "is_complete": { "type": "boolean" }
                            },
                            "required": ["last_file_path", "is_complete"]
                        }
                    },
                    "required": []
                }),
            ),
            tool(
                "validate_rule",
                "Check that an ast-grep YAML rule parses and, when test_code is given, report what it matches there. Use it before rule_search or rule_replace.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "rule_config": { "type": "string", "description": "YAML rule configuration to validate (must include id, language, and rule fields)" },
                        "test_code": { "type": "string", "description": "Optional code sample to test the rule against" }
                    },
                    "required": ["rule_config"]
                }),
            ),
            tool(
                "create_rule",
                "Save an ast-grep YAML rule under its id so it can be reused later with get_rule.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "rule_config": { "type": "string", "description": "Complete YAML rule configuration with id, language, rule, and optional fix/constraints" },
                        "overwrite": { "type": "boolean", "default": false, "description": "Whether to overwrite existing rule with same ID" }
                    },
                    "required": ["rule_config"]
                }),
            ),
            tool(
                "list_rules",
                "List saved rules with their ids, languages and descriptions.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "language": { "type": "string", "description": "Filter rules by programming language" },
                        "severity": { "type": "string", "description": "Filter rules by severity level (info, warning, error)" }
                    }
                }),
            ),
            tool(
                "get_rule",
                "Return the YAML of a saved rule by id, ready to pass to rule_search or rule_replace.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "rule_id": { "type": "string", "description": "ID of the rule to retrieve" }
                    },
                    "required": ["rule_id"]
                }),
            ),
            tool(
                "delete_rule",
                "Delete a saved rule by id. This cannot be undone.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "rule_id": { "type": "string", "description": "ID of the rule to delete" }
                    },
                    "required": ["rule_id"]
                }),
            ),
            tool(
                "generate_ast",
                "Show how a piece of code parses: the syntax tree and its node kinds. Use it when a pattern does not match, to see the real structure of the target code, and to find the node kind for a selector or a kind rule.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "code": { "type": "string", "description": "Source code to parse and generate AST for" },
                        "language": { "type": "string", "description": "Programming language for correct AST generation" }
                    },
                    "required": ["code", "language"]
                }),
            ),
            tool(
                "validate_pattern",
                "Check that a pattern parses and, when test_code is given, whether it matches there. Returns hints for fixing a pattern that does not match.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "pattern": { "type": "string", "description": "AST pattern to validate (e.g., 'console.log($VAR)')" },
                        "language": { "type": "string", "description": "Programming language for pattern validation" },
                        "test_code": { "type": "string", "description": "Optional code sample to test the pattern against" },
                        "context": { "type": "string", "description": "Optional context or intended use case for the pattern" }
                    },
                    "required": ["pattern", "language"]
                }),
            ),
            tool(
                "explore_patterns",
                "Browse a catalog of example patterns, filtered by language, category, complexity or keyword.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "language": { "type": "string", "description": "Filter patterns by programming language (e.g., 'javascript', 'rust', 'python')" },
                        "category": { "type": "string", "description": "Filter patterns by category (e.g., 'functions', 'variables', 'loops')" },
                        "complexity": { "type": "string", "enum": ["beginner", "intermediate", "advanced"], "description": "Filter patterns by complexity level" },
                        "search": { "type": "string", "description": "Search patterns by keyword in pattern text, description, or tags" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20, "description": "Maximum number of patterns to return" }
                    }
                }),
            ),
            tool(
                "analyze_refactoring",
                "Analyze a code fragment as a candidate for extraction into a function: which outside variables it reads and writes, what it declares, its side effects, and a suggested signature. Changes nothing.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "fragment": { "type": "string", "description": "Code fragment to analyze for extraction (the code you want to extract into a function)" },
                        "context": { "type": "string", "description": "Full context code containing the fragment (the complete function/method/class where the fragment appears)" },
                        "language": { "type": "string", "description": "Programming language (javascript, typescript, python, rust, java, go, etc.)" }
                    },
                    "required": ["fragment", "context", "language"]
                }),
            ),
            tool(
                "extract_function",
                "Extract a code fragment into a new function: returns the new function and the call that replaces the fragment, based on the same analysis as analyze_refactoring.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "fragment": { "type": "string", "description": "Code fragment to extract into a function (the code you want to extract)" },
                        "context": { "type": "string", "description": "Full context code containing the fragment (complete function/method/class where fragment appears)" },
                        "language": { "type": "string", "description": "Programming language (javascript, typescript, python, rust, java, go, etc.)" },
                        "function_name": { "type": "string", "description": "Name for the extracted function" },
                        "dry_run": { "type": "boolean", "default": true, "description": "Whether to preview changes only (default: true)" },
                        "path_pattern": { "type": "string", "description": "Path pattern for file operations (optional, for future file-based operations)" }
                    },
                    "required": ["fragment", "context", "language", "function_name"]
                }),
            ),
            tool(
                "refactor",
                "Apply a refactoring from the catalog (list_refactorings shows the ids) to files matched by path_pattern. Previews by default. The match is a single expression or statement; to extract several statements use extract_function.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "refactoring_id": { "type": "string", "description": "ID of the refactoring to apply (e.g., 'extract_method', 'rename_symbol', 'extract_variable')" },
                        "pattern_example": { "type": "string", "description": "Optional: override the default pattern with a specific code example to match" },
                        "options": {
                            "type": "object",
                            "properties": {
                                "function_name": { "type": "string", "description": "Name for extracted function/method (required for extract_method)" },
                                "variable_name": { "type": "string", "description": "Name for extracted variable (required for extract_variable)" },
                                "class_name": { "type": "string", "description": "Name for extracted class (required for extract_class)" },
                                "new_name": { "type": "string", "description": "New name for symbol (required for rename_symbol)" },
                                "scope": { "type": "string", "enum": ["file", "directory", "project"], "default": "file", "description": "Scope of refactoring operation" },
                                "preview": { "type": "boolean", "default": true, "description": "Preview changes without applying them" },
                                "max_matches": { "type": "integer", "default": 1000, "description": "Maximum number of matches to process" },
                                "path_pattern": { "type": "string", "description": "Glob pattern for files to refactor (e.g., 'src/**/*.js')" },
                                "language": { "type": "string", "description": "Programming language (required)" }
                            }
                        }
                    },
                    "required": ["refactoring_id"]
                }),
            ),
            tool(
                "validate_refactoring",
                "Try a catalog refactoring on sample code and report whether it matches and what it would produce.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "refactoring_id": { "type": "string", "description": "ID of the refactoring to validate" },
                        "test_code": { "type": "string", "description": "Sample code to test the refactoring pattern against" },
                        "language": { "type": "string", "description": "Programming language of the test code" },
                        "custom_pattern": { "type": "string", "description": "Optional: custom pattern to test instead of the default" }
                    },
                    "required": ["refactoring_id", "test_code", "language"]
                }),
            ),
            tool(
                "list_refactorings",
                "List the catalog refactorings with their ids, categories and supported languages.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "language": { "type": "string", "description": "Filter refactorings by programming language" },
                        "category": { "type": "string", "description": "Filter by category (composing_methods, organizing_data, simplifying_conditionals, organizing_code)" }
                    }
                }),
            ),
            tool(
                "get_refactoring_info",
                "Show one catalog refactoring: its pattern, required options, preconditions and examples.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "refactoring_id": { "type": "string", "description": "ID of the refactoring to get information about" }
                    },
                    "required": ["refactoring_id"]
                }),
            ),
        ])
    }

    pub fn parse_param<T>(request: &CallToolRequestParams) -> Result<T, ErrorData>
    where
        T: serde::de::DeserializeOwned,
    {
        serde_json::from_value(serde_json::Value::Object(
            request.arguments.clone().unwrap_or_default(),
        ))
        .map_err(|e| ErrorData::invalid_params(Cow::Owned(e.to_string()), None))
    }

    pub fn create_success_result<T>(result: &T) -> Result<CallToolResult, ErrorData>
    where
        T: serde::Serialize,
    {
        let json_value = serde_json::to_value(result)
            .map_err(|e| ErrorData::internal_error(Cow::Owned(e.to_string()), None))?;
        Ok(CallToolResult::success(vec![ContentBlock::json(
            json_value,
        )?]))
    }

    pub async fn handle_validate_rule(
        param: RuleValidateParam,
    ) -> Result<CallToolResult, ErrorData> {
        let result = validate_rule(param).await.map_err(ErrorData::from)?;
        Self::create_success_result(&result)
    }

    pub fn list_languages() -> ListLanguagesResult {
        // List all supported languages manually since all_languages() may not exist
        let languages = vec![
            "bash",
            "c",
            "cpp",
            "csharp",
            "css",
            "dart",
            "elixir",
            "go",
            "haskell",
            "html",
            "java",
            "javascript",
            "json",
            "kotlin",
            "lua",
            "php",
            "python",
            "ruby",
            "rust",
            "scala",
            "swift",
            "typescript",
            "tsx",
            "yaml",
        ]
        .into_iter()
        .map(|s| s.to_string())
        .collect();

        ListLanguagesResult { languages }
    }
}
