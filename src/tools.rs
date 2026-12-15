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
                "Find code in files by syntax structure rather than text. Use it instead of text search when the match depends on code shape: every call to a function whatever its arguments, a declaration form, a usage to migrate. A pattern is code with holes: $NAME matches exactly one node, $$$NAME matches zero or more (arguments, parameters, statements). Examples: 'console.log($$$ARGS)', 'function $NAME($$$PARAMS) { $$$BODY }'. A pattern must parse as one syntax node; when it does not, the error says how to wrap it and use selector. Code inside a macro call (Rust assert_eq!, vec!) matches only a pattern that includes the macro call. Returns matches per file with captured variables and line and column positions, counted from 0.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "path_pattern": { "type": "string", "description": "A file path, a directory (searched recursively), or a glob such as 'src/**/*.{ts,tsx}', relative to the project root" },
                        "pattern": { "type": "string", "description": "Code to match, with $NAME for one node and $$$NAME for zero or more nodes" },
                        "language": { "type": "string", "description": "Language of the target files (javascript, typescript, tsx, python, rust, go, java, ...; list_languages gives all names)" },
                        "max_results": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20, "description": "Maximum files examined per call. When more remain, the result carries a next_cursor; pass it back as cursor" },
                        "max_file_size": { "type": "integer", "minimum": 1024, "maximum": 1073741824, "description": "Skip files larger than this many bytes" },
                        "cursor": {
                            "type": "object",
                            "description": "The next_cursor from the previous call; continues where that call stopped",
                            "properties": {
                                "last_file_path": { "type": "string" },
                                "is_complete": { "type": "boolean" }
                            },
                            "required": ["last_file_path", "is_complete"]
                        },
                        "strictness": { "type": "string", "enum": ["cst", "smart", "ast", "relaxed", "signature"], "description": "How closely code must follow the pattern. smart (default) skips unnamed nodes (punctuation such as a trailing comma) and comments in the code; cst requires every node, punctuation and comments included; ast skips unnamed nodes but not comments; relaxed skips unnamed nodes and comments; signature is like relaxed but compares node kinds only, ignoring identifier and literal text. When rewriting, levels other than smart and cst can leave the match's trailing punctuation in place (an ast-grep limitation), so preview first" },
                        "selector": { "type": "string", "description": "Node kind to match inside the pattern, for code that does not parse alone. Example: pattern 'class A { foo() { $$$ } }' with selector 'method_definition' matches the method. generate_ast shows node kinds" },
                        "context": { "type": "string", "description": "Surrounding code to parse the fragment in, used in place of pattern. Set it only together with selector; without selector the call fails" },
                        "context_before": { "type": "integer", "minimum": 0, "description": "Lines of source to include before each match" },
                        "context_after": { "type": "integer", "minimum": 0, "description": "Lines of source to include after each match" },
                        "context_lines": { "type": "integer", "minimum": 0, "description": "Lines of source to include before and after each match (like grep -C)" }
                    },
                    "required": ["path_pattern", "pattern", "language"]
                }),
            ),
            tool(
                "file_replace",
                "Rewrite code in files by syntax structure. The replacement can reuse variables the pattern captures: pattern 'console.log($$$ARGS)' with replacement 'logger.debug($$$ARGS)'. By default it previews: nothing is written, the result links one diff resource per file and carries a preview_id. To apply exactly what you reviewed, call again with only that preview_id. Without preview_id, path_pattern, pattern, replacement and language are required. dry_run defaults to true; with preview_id, omit it or set it to false. Pattern rules are the same as file_search.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "path_pattern": { "type": "string", "description": "A file path, a directory (processed recursively), or a glob such as 'src/**/*.{ts,tsx}', relative to the project root" },
                        "pattern": { "type": "string", "description": "Code to match, with $NAME for one node and $$$NAME for zero or more nodes" },
                        "replacement": { "type": "string", "description": "Code to put in place of each match; may use the variables captured by pattern" },
                        "language": { "type": "string", "description": "Language of the target files" },
                        "strictness": { "type": "string", "enum": ["cst", "smart", "ast", "relaxed", "signature"], "description": "How closely code must follow the pattern. smart (default) skips unnamed nodes (punctuation such as a trailing comma) and comments in the code; cst requires every node, punctuation and comments included; ast skips unnamed nodes but not comments; relaxed skips unnamed nodes and comments; signature is like relaxed but compares node kinds only, ignoring identifier and literal text. When rewriting, levels other than smart and cst can leave the match's trailing punctuation in place (an ast-grep limitation), so preview first" },
                        "selector": { "type": "string", "description": "Node kind to match inside the pattern, for code that does not parse alone. generate_ast shows node kinds" },
                        "context": { "type": "string", "description": "Surrounding code to parse the fragment in, used in place of pattern. Set it only together with selector; without selector the call fails" },
                        "max_results": { "type": "integer", "minimum": 1, "maximum": 10000, "description": "Maximum files processed per call. When more remain, the result carries a next_cursor; pass it back as cursor" },
                        "max_file_size": { "type": "integer", "minimum": 1024, "maximum": 1073741824, "description": "Skip files larger than this many bytes" },
                        "dry_run": { "type": "boolean", "default": true, "description": "true (default) stores a preview and writes nothing; false writes the changes to the files. With preview_id, omit it or set it to false" },
                        "preview_id": { "type": "string", "description": "The preview_id from an earlier dry run. Applies exactly that stored preview; fails if any file has changed since. Pass it alone" },
                        "summary_only": { "type": "boolean", "default": false, "description": "Return change counts per file instead of every diff; use it for large rewrites" },
                        "include_samples": { "type": "boolean", "default": false, "description": "With summary_only, also return the first few changes per file" },
                        "max_samples": { "type": "integer", "default": 3, "minimum": 1, "maximum": 20, "description": "Sample changes per file when include_samples is set" },
                        "cursor": {
                            "type": "object",
                            "description": "The next_cursor from the previous call; continues where that call stopped",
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
                "Match a pattern against a code string you pass in; no file is read. Use it to try a pattern on a small sample before file_search. Pattern rules are the same as file_search.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "code": { "type": "string", "description": "Source code to search in" },
                        "pattern": { "type": "string", "description": "Code to match, with $NAME for one node and $$$NAME for zero or more nodes" },
                        "language": { "type": "string", "description": "Language of the code (javascript, typescript, tsx, python, rust, go, java, ...)" },
                        "strictness": { "type": "string", "enum": ["cst", "smart", "ast", "relaxed", "signature"], "description": "How closely code must follow the pattern. smart (default) skips unnamed nodes (punctuation such as a trailing comma) and comments in the code; cst requires every node, punctuation and comments included; ast skips unnamed nodes but not comments; relaxed skips unnamed nodes and comments; signature is like relaxed but compares node kinds only, ignoring identifier and literal text. When rewriting, levels other than smart and cst can leave the match's trailing punctuation in place (an ast-grep limitation), so preview first" },
                        "selector": { "type": "string", "description": "Node kind to match inside the pattern, for code that does not parse alone. generate_ast shows node kinds" },
                        "context": { "type": "string", "description": "Surrounding code to parse the fragment in, used in place of pattern. Set it only together with selector; without selector the call fails" },
                        "context_before": { "type": "integer", "minimum": 0, "description": "Lines of source to include before each match" },
                        "context_after": { "type": "integer", "minimum": 0, "description": "Lines of source to include after each match" },
                        "context_lines": { "type": "integer", "minimum": 0, "description": "Lines of source to include before and after each match (like grep -C)" }
                    },
                    "required": ["code", "pattern", "language"]
                }),
            ),
            tool(
                "replace",
                "Rewrite a code string you pass in with a pattern and replacement, and return the new code; no file is touched. Use it to try a rewrite on a small sample before file_replace.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "code": { "type": "string", "description": "Source code to rewrite" },
                        "pattern": { "type": "string", "description": "Code to match, with $NAME for one node and $$$NAME for zero or more nodes" },
                        "replacement": { "type": "string", "description": "Code to put in place of each match; may use the variables captured by pattern" },
                        "language": { "type": "string", "description": "Language of the code" },
                        "strictness": { "type": "string", "enum": ["cst", "smart", "ast", "relaxed", "signature"], "description": "How closely code must follow the pattern. smart (default) skips unnamed nodes (punctuation such as a trailing comma) and comments in the code; cst requires every node, punctuation and comments included; ast skips unnamed nodes but not comments; relaxed skips unnamed nodes and comments; signature is like relaxed but compares node kinds only, ignoring identifier and literal text. When rewriting, levels other than smart and cst can leave the match's trailing punctuation in place (an ast-grep limitation), so preview first" },
                        "selector": { "type": "string", "description": "Node kind to match inside the pattern, for code that does not parse alone. generate_ast shows node kinds" },
                        "context": { "type": "string", "description": "Surrounding code to parse the fragment in, used in place of pattern. Set it only together with selector; without selector the call fails" }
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
                "Search files with an ast-grep YAML rule. Use it when one pattern cannot express the condition: matching by node kind or regex, or combining patterns with inside, has, not, any and all. The rule needs id, language and rule fields, and runs only on files of its language that its files and ignores globs allow. Check a new rule with validate_rule first.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "rule_config": { "type": "string", "description": "YAML rule with id, language and rule, and optionally constraints, transform and files/ignores" },
                        "path_pattern": { "type": "string", "description": "A file path, a directory, or a glob relative to the project root. Omit to search every file under the project root" },
                        "max_results": { "type": "integer", "minimum": 1, "maximum": 10000, "description": "Maximum files processed per call. When more remain, the result carries a next_cursor; pass it back as cursor" },
                        "max_file_size": { "type": "integer", "minimum": 1024, "maximum": 1073741824, "description": "Skip files larger than this many bytes" },
                        "cursor": {
                            "type": "object",
                            "description": "The next_cursor from the previous call; continues where that call stopped",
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
                "Rewrite files with an ast-grep YAML rule that has a fix field. Use it when the match needs conditions a single pattern cannot express. The rule runs only on files of its language. The fix can use the variables the rule captures ($NAME and $$$NAME). By default it previews: nothing is written, the result links one diff resource per file and carries a preview_id. To apply exactly what you reviewed, call again with only that preview_id. Without preview_id, rule_config is required. dry_run defaults to true; with preview_id, omit it or set it to false.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "rule_config": { "type": "string", "description": "YAML rule with id, language, rule and a fix field" },
                        "path_pattern": { "type": "string", "description": "A file path, a directory, or a glob relative to the project root. Omit to process every file under the project root" },
                        "max_results": { "type": "integer", "minimum": 1, "maximum": 10000, "description": "Maximum files processed per call. When more remain, the result carries a next_cursor; pass it back as cursor" },
                        "max_file_size": { "type": "integer", "minimum": 1024, "maximum": 1073741824, "description": "Skip files larger than this many bytes" },
                        "dry_run": { "type": "boolean", "default": true, "description": "true (default) stores a preview and writes nothing; false writes the changes to the files. With preview_id, omit it or set it to false" },
                        "preview_id": { "type": "string", "description": "The preview_id from an earlier dry run. Applies exactly that stored preview; fails if any file has changed since. Pass it alone" },
                        "summary_only": { "type": "boolean", "default": false, "description": "Return summary statistics instead of every diff" },
                        "cursor": {
                            "type": "object",
                            "description": "The next_cursor from the previous call; continues where that call stopped",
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
                "Check that an ast-grep YAML rule parses as ast-grep requires (id and language needed, unknown keys rejected) and, when test_code is given, report what it matches there. Use it before rule_search or rule_replace.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "rule_config": { "type": "string", "description": "YAML rule to validate; it needs id, language and rule fields" },
                        "test_code": { "type": "string", "description": "Code to test the rule against (optional)" }
                    },
                    "required": ["rule_config"]
                }),
            ),
            tool(
                "create_rule",
                "Save an ast-grep YAML rule under its id, for later reuse with get_rule.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "rule_config": { "type": "string", "description": "Complete YAML rule with id, language, rule and optional fix and constraints" },
                        "overwrite": { "type": "boolean", "default": false, "description": "true replaces an existing rule with the same id; false (default) fails when that id exists" }
                    },
                    "required": ["rule_config"]
                }),
            ),
            tool(
                "list_rules",
                "List saved rules with their ids, languages and descriptions. A rule without severity lists as hint; a file that fails to parse is listed with its error.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "language": { "type": "string", "description": "Return only rules in this language" },
                        "severity": { "type": "string", "description": "Return only rules of this severity (hint, info, warning, error)" }
                    }
                }),
            ),
            tool(
                "get_rule",
                "Return a saved rule by id as ast-grep parses it, or the raw file and an error when it fails to parse.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "rule_id": { "type": "string", "description": "Id of the rule to return" }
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
                        "rule_id": { "type": "string", "description": "Id of the rule to delete" }
                    },
                    "required": ["rule_id"]
                }),
            ),
            tool(
                "generate_ast",
                "Show how code parses: its syntax tree and node kinds. Use it when a pattern does not match, to see the target code's real structure, and to find the node kind for a selector or a kind rule.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "code": { "type": "string", "description": "Source code to parse" },
                        "language": { "type": "string", "description": "Language of the code" }
                    },
                    "required": ["code", "language"]
                }),
            ),
            tool(
                "validate_pattern",
                "Check that a pattern parses and, when test_code is given, whether it matches there. Returns hints for fixing a pattern that fails to match.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "pattern": { "type": "string", "description": "Pattern to validate, such as 'console.log($VAR)'" },
                        "language": { "type": "string", "description": "Language of the pattern" },
                        "test_code": { "type": "string", "description": "Code to test the pattern against (optional)" },
                        "context": { "type": "string", "description": "What the pattern is for (optional)" }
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
                        "language": { "type": "string", "description": "Return only patterns in this language, such as 'javascript', 'rust' or 'python'" },
                        "category": { "type": "string", "description": "Return only patterns in this category, such as 'functions', 'variables' or 'loops'" },
                        "complexity": { "type": "string", "enum": ["beginner", "intermediate", "advanced"], "description": "Return only patterns of this complexity" },
                        "search": { "type": "string", "description": "Keyword to look for in pattern text, description and tags" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20, "description": "Maximum number of patterns to return" }
                    }
                }),
            ),
            tool(
                "analyze_refactoring",
                "Analyze a code fragment as a candidate for extraction into a function. Reports the outside variables it reads and writes, what it declares, its side effects, and a suggested signature. Changes nothing.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "fragment": { "type": "string", "description": "The code to extract into a function" },
                        "context": { "type": "string", "description": "The complete function, method or class that contains the fragment" },
                        "language": { "type": "string", "description": "Language of the code (javascript, typescript, python, rust, java, go, ...)" }
                    },
                    "required": ["fragment", "context", "language"]
                }),
            ),
            tool(
                "extract_function",
                "Extract a code fragment into a new function. Returns the new function and the call that replaces the fragment, using the same analysis as analyze_refactoring.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "fragment": { "type": "string", "description": "The code to extract into a function" },
                        "context": { "type": "string", "description": "The complete function, method or class that contains the fragment" },
                        "language": { "type": "string", "description": "Language of the code (javascript, typescript, python, rust, java, go, ...)" },
                        "function_name": { "type": "string", "description": "Name for the extracted function" },
                        "dry_run": { "type": "boolean", "default": true, "description": "true (default) previews the change only" },
                        "path_pattern": { "type": "string", "description": "Optional; reserved for future file-based operations" }
                    },
                    "required": ["fragment", "context", "language", "function_name"]
                }),
            ),
            tool(
                "refactor",
                "Apply a catalog refactoring (list_refactorings shows the ids) to the files matched by path_pattern. Previews by default. A match is a single expression or statement; to extract several statements, use extract_function.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "refactoring_id": { "type": "string", "description": "Id of the refactoring to apply, such as 'extract_method', 'rename_symbol' or 'extract_variable'" },
                        "pattern_example": { "type": "string", "description": "A code example to match in place of the refactoring's default pattern (optional)" },
                        "options": {
                            "type": "object",
                            "properties": {
                                "function_name": { "type": "string", "description": "Name for the extracted function or method; required for extract_method" },
                                "variable_name": { "type": "string", "description": "Name for the extracted variable; required for extract_variable" },
                                "class_name": { "type": "string", "description": "Name for the extracted class; required for extract_class" },
                                "new_name": { "type": "string", "description": "New name for the symbol; required for rename_symbol" },
                                "scope": { "type": "string", "enum": ["file", "directory", "project"], "default": "file", "description": "How far the refactoring reaches" },
                                "preview": { "type": "boolean", "default": true, "description": "true (default) previews the changes without applying them" },
                                "max_matches": { "type": "integer", "default": 1000, "description": "Maximum matches to process" },
                                "path_pattern": { "type": "string", "description": "Glob for the files to refactor, such as 'src/**/*.js'" },
                                "language": { "type": "string", "description": "Language of the files; required" }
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
                        "refactoring_id": { "type": "string", "description": "Id of the refactoring to validate" },
                        "test_code": { "type": "string", "description": "Sample code to test the refactoring pattern against" },
                        "language": { "type": "string", "description": "Language of the test code" },
                        "custom_pattern": { "type": "string", "description": "A pattern to test in place of the refactoring's default (optional)" }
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
                        "language": { "type": "string", "description": "Return only refactorings that support this language" },
                        "category": { "type": "string", "description": "Return only this category: composing_methods, organizing_data, simplifying_conditionals or organizing_code" }
                    }
                }),
            ),
            tool(
                "get_refactoring_info",
                "Show one catalog refactoring: its pattern, required options, preconditions and examples.",
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "refactoring_id": { "type": "string", "description": "Id of the refactoring to describe" }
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
