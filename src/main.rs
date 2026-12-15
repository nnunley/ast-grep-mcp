//! # ast-grep MCP Service Binary
//!
//! This is the main binary for the ast-grep MCP (Model Context Protocol) service.
//! It provides both MCP server functionality and CLI commands for testing and debugging.
//!
//! ## Usage Modes
//!
//! ### MCP Server Mode (Default)
//! ```bash
//! ast-grep-mcp
//! # or explicitly:
//! ast-grep-mcp serve
//! ```
//!
//! ### CLI Testing Mode
//! ```bash
//! # Search for patterns in code
//! ast-grep-mcp search --pattern "console.log($VAR)" --language javascript --code "console.log('hello')"
//!
//! # Search across files
//! ast-grep-mcp file-search --pattern "fn $NAME($ARGS)" --language rust --path-pattern "src/**/*.rs"
//!
//! # Generate AST for debugging patterns
//! ast-grep-mcp generate-ast --language javascript --code "function test() {}"
//! ```
//!
//! ## Configuration
//!
//! The service can be configured via command-line arguments:
//! - `--root-dir`: Specify search directories (can be used multiple times)
//! - `--max-file-size`: Set maximum file size to process
//! - `--max-concurrency`: Control concurrent file operations
//! - `--rules-dir`: Directory for storing custom rules

use anyhow::Result;
use clap::{Parser, Subcommand};
use rmcp::{ServiceExt, transport::stdio};
use std::path::PathBuf;
use tracing_subscriber::{self, filter::EnvFilter};

use ast_grep_mcp::{
    GenerateAstParam, RuleReplaceParam, RuleSearchParam, SearchParam,
    ast_grep_service::AstGrepService, config::ServiceConfig, types::*,
};

/// ast-grep MCP server: search and rewrite code by syntax structure
#[derive(Parser, Debug)]
#[command(name = "ast-grep-mcp")]
#[command(about = "Model Context Protocol server for ast-grep with CLI testing support")]
#[command(version)]
struct Args {
    #[command(subcommand)]
    command: Option<Commands>,

    #[command(flatten)]
    global: GlobalArgs,
}

#[derive(Parser, Debug)]
struct GlobalArgs {
    /// Root directory to search; repeat the flag to add more
    #[arg(
        short = 'd',
        long = "root-dir",
        help = "Root directory to search; repeat the flag to add more (default: current directory)",
        value_name = "PATH"
    )]
    root_directories: Vec<PathBuf>,

    /// Maximum file size to process (in bytes)
    #[arg(
        long = "max-file-size",
        default_value = "52428800", // 50MB
        help = "Maximum file size to process in bytes"
    )]
    max_file_size: u64,

    /// Maximum concurrent file operations
    #[arg(
        long = "max-concurrency",
        default_value = "10",
        help = "Maximum concurrent file operations"
    )]
    max_concurrency: usize,

    /// Maximum results returned per search
    #[arg(
        long = "limit",
        default_value = "1000",
        help = "Maximum results returned per search"
    )]
    limit: usize,

    /// Directory for storing custom rules
    #[arg(
        long = "rules-dir",
        help = "Directory for storing custom rules (default: ~/.ast-grep-mcp/rules)",
        value_name = "PATH"
    )]
    rules_directory: Option<PathBuf>,

    /// Maximum compiled patterns to cache
    #[arg(
        long = "pattern-cache-size",
        default_value = "1000",
        help = "Maximum compiled patterns to cache"
    )]
    pattern_cache_size: usize,

    /// Path to sgconfig.yml file
    #[arg(
        long = "config",
        help = "Path to sgconfig.yml file (defaults to auto-discovery)",
        value_name = "PATH"
    )]
    sg_config_path: Option<PathBuf>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Start MCP server (default mode)
    Serve,
    /// Search a code string or file for a pattern
    Search {
        /// Pattern to search for
        #[arg(short, long)]
        pattern: String,
        /// Programming language
        #[arg(short, long)]
        language: String,
        /// Code to search in (use - for stdin)
        #[arg(long)]
        code: Option<String>,
        /// File to search in
        #[arg(short, long)]
        file: Option<PathBuf>,
    },
    /// Search files for a pattern
    FileSearch {
        /// Pattern to search for
        #[arg(short, long)]
        pattern: String,
        /// Programming language
        #[arg(short, long)]
        language: String,
        /// Glob of the files to process
        #[arg(long, default_value = "**/*")]
        path_pattern: String,
        /// Maximum results
        #[arg(long, default_value = "100")]
        max_results: usize,
    },
    /// Search files with a YAML rule
    RuleSearch {
        /// Rule file path
        #[arg(short, long)]
        rule: PathBuf,
        /// Glob of the files to process
        #[arg(long)]
        path_pattern: Option<String>,
        /// Maximum results
        #[arg(long, default_value = "100")]
        max_results: usize,
    },
    /// Rewrite files with a YAML rule
    RuleReplace {
        /// Rule file path
        #[arg(short, long)]
        rule: PathBuf,
        /// Glob of the files to process
        #[arg(long)]
        path_pattern: Option<String>,
        /// Write the changes to the files (default: preview only)
        #[arg(long)]
        apply: bool,
        /// Show summary only
        #[arg(long)]
        summary_only: bool,
        /// Maximum results
        #[arg(long, default_value = "100")]
        max_results: usize,
    },
    /// Print the syntax tree of code
    GenerateAst {
        /// Programming language
        #[arg(short, long)]
        language: String,
        /// Code to analyze (use - for stdin)
        #[arg(long)]
        code: Option<String>,
        /// File to analyze
        #[arg(short, long)]
        file: Option<PathBuf>,
    },
    /// Analyze a code fragment as a candidate for extraction into a function
    AnalyzeRefactoring {
        /// Programming language
        #[arg(short, long)]
        language: String,
        /// The code fragment to extract
        #[arg(long)]
        fragment: String,
        /// The complete function, method or class containing the fragment
        #[arg(long)]
        context: Option<String>,
        /// File containing the full context
        #[arg(short, long)]
        file: Option<PathBuf>,
        /// Line range of the fragment as "start:end" (1-based, inclusive)
        #[arg(long)]
        fragment_lines: Option<String>,
    },
}

/// Main entry point for the ast-grep MCP service.
///
/// Handles both MCP server mode (default) and CLI testing commands.
/// In MCP mode, logging is minimized to avoid interfering with the JSON protocol.
#[tokio::main]
#[tracing::instrument]
async fn main() -> Result<()> {
    // Parse command line arguments
    let args = Args::parse();

    // Initialize the tracing subscriber based on mode
    let is_mcp_mode = matches!(args.command, Some(Commands::Serve) | None);

    if is_mcp_mode {
        // For MCP mode, disable all logging to avoid interfering with JSON protocol
        // MCP clients expect clean JSON over stdio
        tracing_subscriber::fmt()
            .with_env_filter(
                EnvFilter::from_default_env().add_directive(tracing::Level::ERROR.into()),
            )
            .with_writer(std::io::stderr)
            .with_ansi(false)
            .init();
    } else {
        // For CLI mode, allow normal logging
        tracing_subscriber::fmt()
            .with_env_filter(
                EnvFilter::from_default_env().add_directive(tracing::Level::WARN.into()),
            )
            .with_writer(std::io::stderr)
            .with_ansi(false)
            .init();
    }

    // Create a custom config from command line arguments
    let config = create_config_from_args(args.global)?;

    match args.command {
        Some(Commands::Serve) | None => {
            // Default MCP server mode - no output to avoid interfering with MCP JSON protocol
            let service = AstGrepService::with_config(config).serve(stdio()).await?;
            service.waiting().await?;
        }
        Some(command) => {
            // CLI command mode
            run_cli_command(command, config).await?;
        }
    }

    Ok(())
}

/// Create a ServiceConfig from command line arguments.
///
/// Applies sensible defaults:
/// - Root directories default to current working directory if none specified
/// - Rules directory defaults to `~/.ast-grep-mcp/rules`
///
/// # Errors
///
/// Returns an error if the current working directory cannot be determined.
fn create_config_from_args(args: GlobalArgs) -> Result<ServiceConfig> {
    let root_directories = if args.root_directories.is_empty() {
        // Default to current working directory
        vec![std::env::current_dir()?]
    } else {
        args.root_directories
    };

    let rules_directory = args.rules_directory.unwrap_or_else(|| {
        // Default to ~/.ast-grep-mcp/rules
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".ast-grep-mcp")
            .join("rules")
    });

    let config = ServiceConfig {
        max_file_size: args.max_file_size,
        max_concurrency: args.max_concurrency,
        limit: args.limit,
        root_directories,
        rules_directory,
        pattern_cache_size: args.pattern_cache_size,
        additional_rule_dirs: Vec::new(),
        util_dirs: Vec::new(),
        sg_config_path: None,
    };

    // Load sgconfig.yml if available
    Ok(config.with_sg_config(args.sg_config_path.as_deref()))
}

/// Run CLI commands for testing and debugging.
///
/// Provides a command-line interface for testing ast-grep functionality
/// without needing to set up a full MCP client. Useful for development
/// and debugging patterns.
///
/// # Supported Commands
///
/// - `search`: Search for patterns in code strings
/// - `file-search`: Search for patterns across files using glob patterns
/// - `rule-search`: Search using YAML rule configurations
/// - `rule-replace`: Replace using YAML rule configurations
/// - `generate-ast`: Generate AST for understanding node structure
async fn run_cli_command(command: Commands, config: ServiceConfig) -> Result<()> {
    let service = AstGrepService::with_config(config);

    match command {
        Commands::Serve => unreachable!(), // Handled in main

        Commands::Search {
            pattern,
            language,
            code,
            file,
        } => {
            let code_content = get_code_content(code, file).await?;
            let param = SearchParam::new(&code_content, &pattern, &language);

            let result = service.search(param).await?;
            println!("Found {} matches:", result.matches.len());
            for (i, match_result) in result.matches.iter().enumerate() {
                println!(
                    "Match {}: {}:{}-{}:{}",
                    i + 1,
                    match_result.start_line,
                    match_result.start_col,
                    match_result.end_line,
                    match_result.end_col
                );
                println!("  Text: {}", match_result.text);
            }
        }

        Commands::FileSearch {
            pattern,
            language,
            path_pattern,
            max_results,
        } => {
            let param = FileSearchParam {
                pattern,
                language,
                path_pattern,
                max_results,
                max_file_size: 1024 * 1024, // 1MB default
                cursor: None,
                strictness: None,
                selector: None,
                context: None,
                context_before: None,
                context_after: None,
                context_lines: None,
            };

            let result = service.file_search(param).await?;
            println!("Found matches in {} files:", result.matches.len());
            for file_match in &result.matches {
                println!(
                    "File: {} ({} matches)",
                    file_match.file_path,
                    file_match.matches.len()
                );
                for (i, match_result) in file_match.matches.iter().enumerate() {
                    println!(
                        "  Match {}: {}:{}-{}:{}",
                        i + 1,
                        match_result.start_line,
                        match_result.start_col,
                        match_result.end_line,
                        match_result.end_col
                    );
                    println!("    Text: {}", match_result.text.trim());
                }
            }
        }

        Commands::RuleSearch {
            rule,
            path_pattern,
            max_results,
        } => {
            let rule_config = std::fs::read_to_string(&rule)?;
            let param = RuleSearchParam {
                rule_config,
                path_pattern,
                max_results,
                max_file_size: 1024 * 1024, // 1MB default
                cursor: None,
            };

            let result = service.rule_search(param).await?;
            println!(
                "Rule search found matches in {} files:",
                result.matches.len()
            );
            for file_match in &result.matches {
                println!(
                    "File: {} ({} matches)",
                    file_match.file_path,
                    file_match.matches.len()
                );
                for (i, match_result) in file_match.matches.iter().enumerate() {
                    println!(
                        "  Match {}: {}:{}-{}:{}",
                        i + 1,
                        match_result.start_line,
                        match_result.start_col,
                        match_result.end_line,
                        match_result.end_col
                    );
                    println!("    Text: {}", match_result.text.trim());
                }
            }
        }

        Commands::RuleReplace {
            rule,
            path_pattern,
            apply,
            summary_only,
            max_results,
        } => {
            let rule_config = std::fs::read_to_string(&rule)?;
            let param = RuleReplaceParam {
                rule_config,
                path_pattern,
                max_results,
                max_file_size: 1024 * 1024, // 1MB default
                dry_run: !apply,            // Invert apply flag
                summary_only,
                cursor: None,
                preview_id: None,
            };

            let result = service.rule_replace(param).await?;

            if apply {
                println!("Applied changes to {} files:", result.files_with_changes);
            } else {
                println!(
                    "DRY RUN - Would modify {} files:",
                    result.files_with_changes
                );
            }

            println!("Total changes: {}", result.total_changes);

            if !summary_only {
                for file_result in &result.file_results {
                    println!("\nFile: {}", file_result.file_path);
                    println!("Changes: {}", file_result.total_changes);
                    for (i, change) in file_result.changes.iter().enumerate() {
                        println!("  Change {}: Line {}", i + 1, change.start_line);
                        println!("    - {}", change.old_text.trim());
                        println!("    + {}", change.new_text.trim());
                    }
                }
            }
        }

        Commands::GenerateAst {
            language,
            code,
            file,
        } => {
            let code_content = get_code_content(code, file).await?;
            let param = GenerateAstParam {
                code: code_content,
                language,
            };

            let result = service.generate_ast(param).await?;
            println!("Language: {}", result.language);
            println!("Code length: {} characters", result.code_length);
            println!("Available node kinds: {}", result.node_kinds.join(", "));
            println!("\nAST structure:");
            println!("{}", result.ast);
        }

        Commands::AnalyzeRefactoring {
            language,
            fragment,
            context,
            file,
            fragment_lines,
        } => {
            let (context_content, actual_fragment) = match (context, file, fragment_lines.as_ref())
            {
                // Direct context provided
                (Some(ctx), None, None) => (ctx, fragment.clone()),

                // File provided, use fragment as-is
                (None, Some(file_path), None) => {
                    let content = std::fs::read_to_string(file_path)?;
                    (content, fragment.clone())
                }

                // File provided with line range for fragment extraction
                (None, Some(file_path), Some(line_range)) => {
                    let content = std::fs::read_to_string(file_path)?;
                    let lines: Vec<&str> = content.lines().collect();

                    // Parse line range (format: "start:end", 1-based inclusive)
                    let parts: Vec<&str> = line_range.split(':').collect();
                    if parts.len() != 2 {
                        anyhow::bail!("Line range must be in format 'start:end' (e.g., '10:15')");
                    }

                    let start_line: usize = parts[0]
                        .parse()
                        .map_err(|_| anyhow::anyhow!("Invalid start line number: {}", parts[0]))?;
                    let end_line: usize = parts[1]
                        .parse()
                        .map_err(|_| anyhow::anyhow!("Invalid end line number: {}", parts[1]))?;

                    if start_line == 0 || end_line == 0 {
                        anyhow::bail!("Line numbers must be 1-based (start from 1)");
                    }

                    if start_line > end_line {
                        anyhow::bail!(
                            "Start line ({}) must be <= end line ({})",
                            start_line,
                            end_line
                        );
                    }

                    if end_line > lines.len() {
                        anyhow::bail!(
                            "End line ({}) exceeds file length ({})",
                            end_line,
                            lines.len()
                        );
                    }

                    // Extract fragment from lines (convert to 0-based indexing)
                    let fragment_lines = &lines[(start_line - 1)..end_line];
                    let extracted_fragment = fragment_lines.join("\n");

                    println!(
                        "📍 Extracted fragment from lines {}-{}:",
                        start_line, end_line
                    );
                    println!("   {}", extracted_fragment.replace('\n', "\\n"));

                    (content, extracted_fragment)
                }

                // Invalid combinations
                (Some(_), Some(_), _) => {
                    anyhow::bail!("Cannot specify both --context and --file");
                }
                (Some(_), None, Some(_)) => {
                    anyhow::bail!("--fragment-lines can only be used with --file");
                }
                (None, None, _) => {
                    anyhow::bail!("Must specify either --context or --file for full context");
                }
            };

            // Test our new refactoring analysis functionality
            use ast_grep_mcp::refactoring::capture_analysis::CaptureAnalysisEngine;

            let engine = CaptureAnalysisEngine::new();

            println!("\n=== Refactoring Analysis Results ===");
            println!("Language: {}", language);
            println!("Fragment: {}", actual_fragment);
            println!("Context length: {} characters", context_content.len());

            match engine.analyze_capture_simple(&actual_fragment, &context_content, &language) {
                Ok(analysis) => {
                    println!("\n📊 Analysis Results:");

                    // External reads (parameters needed)
                    println!("\n🔗 External Variables (Parameters):");
                    for var in &analysis.external_reads {
                        println!(
                            "  - {} ({:?} from scope level {})",
                            var.name, var.usage_type, var.scope_level
                        );
                    }

                    // External writes (variables modified)
                    println!("\n✏️  External Writes (Modified Variables):");
                    for var in &analysis.external_writes {
                        println!(
                            "  - {} ({:?} from scope level {})",
                            var.name, var.usage_type, var.scope_level
                        );
                    }

                    // Internal declarations
                    println!("\n📋 Internal Declarations:");
                    for var in &analysis.internal_declarations {
                        println!("  - {} ({:?})", var.name, var.usage_type);
                    }

                    // Return values detected
                    println!("\n🔄 Return Values Detected:");
                    for ret in &analysis.return_values {
                        if let Some(ref inferred_type) = ret.inferred_type {
                            println!("  - {} (type: {})", ret.expression, inferred_type);
                        } else {
                            println!("  - {}", ret.expression);
                        }
                    }

                    // Suggested return strategy
                    println!("\n💡 Suggested Return Strategy:");
                    if let Some(ref strategy) = analysis.suggested_return {
                        match strategy {
                            ast_grep_mcp::refactoring::capture_analysis::ReturnStrategy::Single { expression, var_type } => {
                                if let Some(typ) = var_type {
                                    println!("  Single return: {} (type: {})", expression, typ);
                                } else {
                                    println!("  Single return: {}", expression);
                                }
                            }
                            ast_grep_mcp::refactoring::capture_analysis::ReturnStrategy::Multiple { values } => {
                                println!("  Multiple return: [{}]", values.join(", "));
                            }
                            ast_grep_mcp::refactoring::capture_analysis::ReturnStrategy::InPlace { modified_params } => {
                                println!("  In-place modification: modify [{}]", modified_params.join(", "));
                            }
                            ast_grep_mcp::refactoring::capture_analysis::ReturnStrategy::Void => {
                                println!("  Void (no return value)");
                            }
                        }
                    } else {
                        println!("  None detected");
                    }

                    // Side effects
                    println!("\n⚡ Side Effects Detected:");
                    if analysis.side_effects.is_empty() {
                        println!("  None (pure function)");
                    } else {
                        for effect in &analysis.side_effects {
                            match effect {
                                ast_grep_mcp::refactoring::capture_analysis::SideEffect::FunctionCall { name, .. } => {
                                    println!("  - Function call: {}", name);
                                }
                                ast_grep_mcp::refactoring::capture_analysis::SideEffect::GlobalMutation { variable } => {
                                    println!("  - Global mutation: {}", variable);
                                }
                                ast_grep_mcp::refactoring::capture_analysis::SideEffect::IOOperation { operation_type } => {
                                    println!("  - I/O operation: {}", operation_type);
                                }
                                ast_grep_mcp::refactoring::capture_analysis::SideEffect::AsyncOperation { operation_type, target } => {
                                    if let Some(target) = target {
                                        println!("  - Async operation: {} ({})", operation_type, target);
                                    } else {
                                        println!("  - Async operation: {}", operation_type);
                                    }
                                }
                                ast_grep_mcp::refactoring::capture_analysis::SideEffect::DOMManipulation { element, action } => {
                                    println!("  - DOM manipulation: {}.{}", element, action);
                                }
                                ast_grep_mcp::refactoring::capture_analysis::SideEffect::NetworkOperation { url, method } => {
                                    println!("  - Network operation: {} {}", method, url);
                                }
                                _ => {
                                    println!("  - Other side effect: {:?}", effect);
                                }
                            }
                        }
                    }

                    // Suggested function signature
                    println!("\n🔧 Suggested Function Signature:");
                    let params: Vec<String> = analysis
                        .external_reads
                        .iter()
                        .map(|var| var.name.clone())
                        .collect();
                    let params_str = if params.is_empty() {
                        String::new()
                    } else {
                        params.join(", ")
                    };

                    match &analysis.suggested_return {
                        Some(ast_grep_mcp::refactoring::capture_analysis::ReturnStrategy::Void) => {
                            println!("  function extractedFunction({}) {{", params_str);
                            println!("    // {}", fragment.replace("\n", "\n    // "));
                            println!("  }}");
                        }
                        Some(
                            ast_grep_mcp::refactoring::capture_analysis::ReturnStrategy::Single {
                                expression,
                                ..
                            },
                        ) => {
                            println!("  function extractedFunction({}) {{", params_str);
                            println!("    // {}", fragment.replace("\n", "\n    // "));
                            println!("    return {};", expression);
                            println!("  }}");
                        }
                        Some(
                            ast_grep_mcp::refactoring::capture_analysis::ReturnStrategy::Multiple {
                                values,
                            },
                        ) => {
                            println!("  function extractedFunction({}) {{", params_str);
                            println!("    // {}", fragment.replace("\n", "\n    // "));
                            println!("    return [{}];", values.join(", "));
                            println!("  }}");
                        }
                        Some(
                            ast_grep_mcp::refactoring::capture_analysis::ReturnStrategy::InPlace {
                                modified_params,
                            },
                        ) => {
                            println!("  function extractedFunction({}) {{", params_str);
                            println!("    // {}", fragment.replace("\n", "\n    // "));
                            println!("    // Modifies: [{}]", modified_params.join(", "));
                            println!("  }}");
                        }
                        None => {
                            println!("  function extractedFunction({}) {{", params_str);
                            println!("    // {}", fragment.replace("\n", "\n    // "));
                            println!("  }}");
                        }
                    }
                }
                Err(e) => {
                    println!("❌ Analysis failed: {}", e);
                }
            }
        }
    }

    Ok(())
}

/// Get code content from either direct input, file, or stdin.
///
/// Supports three input methods:
/// 1. Direct code string via `--code`
/// 2. File path via `--file`
/// 3. Stdin when `--code -` is specified
///
/// # Arguments
///
/// * `code` - Optional code string (use "-" for stdin)
/// * `file` - Optional file path to read from
///
/// # Errors
///
/// - Returns error if both code and file are specified
/// - Returns error if neither code nor file are specified
/// - Returns error if file cannot be read
/// - Returns error if stdin cannot be read
async fn get_code_content(code: Option<String>, file: Option<PathBuf>) -> Result<String> {
    match (code, file) {
        (Some(code), None) => {
            if code == "-" {
                // Read from stdin
                use tokio::io::{self, AsyncReadExt};
                let mut stdin = io::stdin();
                let mut buffer = String::new();
                stdin.read_to_string(&mut buffer).await?;
                Ok(buffer)
            } else {
                Ok(code)
            }
        }
        (None, Some(file)) => Ok(std::fs::read_to_string(file)?),
        (Some(_), Some(_)) => {
            anyhow::bail!("Cannot specify both --code and --file");
        }
        (None, None) => {
            anyhow::bail!("Must specify either --code or --file");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn test_create_config_from_args_defaults() {
        let args = GlobalArgs {
            root_directories: vec![],
            max_file_size: 1024,
            max_concurrency: 5,
            limit: 100,
            rules_directory: None,
            pattern_cache_size: 500,
            sg_config_path: None,
        };

        let config = create_config_from_args(args).unwrap();
        assert_eq!(config.max_file_size, 1024);
        assert_eq!(config.max_concurrency, 5);
        assert_eq!(config.limit, 100);
        assert_eq!(config.pattern_cache_size, 500);
        assert!(!config.root_directories.is_empty()); // Should default to current dir
        assert!(
            config
                .rules_directory
                .to_string_lossy()
                .contains(".ast-grep-mcp")
        );
    }

    #[test]
    fn test_create_config_from_args_custom() {
        let temp_dir = TempDir::new().unwrap();
        let custom_root = temp_dir.path().to_path_buf();
        let custom_rules = temp_dir.path().join("rules");

        let args = GlobalArgs {
            root_directories: vec![custom_root.clone()],
            max_file_size: 2048,
            max_concurrency: 10,
            limit: 200,
            rules_directory: Some(custom_rules.clone()),
            pattern_cache_size: 1000,
            sg_config_path: None,
        };

        let config = create_config_from_args(args).unwrap();
        assert_eq!(config.max_file_size, 2048);
        assert_eq!(config.max_concurrency, 10);
        assert_eq!(config.limit, 200);
        assert_eq!(config.pattern_cache_size, 1000);
        assert_eq!(config.root_directories, vec![custom_root]);
        assert_eq!(config.rules_directory, custom_rules);
    }

    #[tokio::test]
    async fn test_get_code_content_direct() {
        let result = get_code_content(Some("test code".to_string()), None)
            .await
            .unwrap();
        assert_eq!(result, "test code");
    }

    #[tokio::test]
    async fn test_get_code_content_file() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.txt");
        fs::write(&test_file, "file content").unwrap();

        let result = get_code_content(None, Some(test_file)).await.unwrap();
        assert_eq!(result, "file content");
    }

    #[tokio::test]
    async fn test_get_code_content_both_specified() {
        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("test.txt");
        fs::write(&test_file, "file content").unwrap();

        let result = get_code_content(Some("code".to_string()), Some(test_file)).await;
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Cannot specify both")
        );
    }

    #[tokio::test]
    async fn test_get_code_content_neither_specified() {
        let result = get_code_content(None, None).await;
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Must specify either")
        );
    }

    #[tokio::test]
    async fn test_get_code_content_nonexistent_file() {
        let result = get_code_content(None, Some(PathBuf::from("/nonexistent/file.txt"))).await;
        assert!(result.is_err());
    }

    #[test]
    fn test_create_config_with_sgconfig_path() {
        let temp_dir = TempDir::new().unwrap();
        let config_path = temp_dir.path().join("custom-sg.yml");

        // Create a simple sgconfig.yml
        let sg_config_content = r#"
ruleDirs:
  - ./custom-rules
"#;
        fs::write(&config_path, sg_config_content).unwrap();
        fs::create_dir_all(temp_dir.path().join("custom-rules")).unwrap();

        let args = GlobalArgs {
            root_directories: vec![temp_dir.path().to_path_buf()],
            max_file_size: 1024,
            max_concurrency: 5,
            limit: 100,
            rules_directory: None,
            pattern_cache_size: 500,
            sg_config_path: Some(config_path),
        };

        let config = create_config_from_args(args).unwrap();
        assert!(config.sg_config_path.is_some());
        assert_eq!(config.additional_rule_dirs.len(), 1);
    }

    #[test]
    fn test_global_args_parsing() {
        // Test that the clap parser accepts the expected arguments
        use clap::Parser;

        let args = Args::try_parse_from([
            "ast-grep-mcp",
            "--root-dir",
            "/tmp",
            "--max-file-size",
            "1000000",
            "--max-concurrency",
            "5",
            "--limit",
            "500",
            "--pattern-cache-size",
            "2000",
            "search",
            "--pattern",
            "test",
            "--language",
            "javascript",
            "--code",
            "test",
        ])
        .unwrap();

        assert_eq!(args.global.root_directories, vec![PathBuf::from("/tmp")]);
        assert_eq!(args.global.max_file_size, 1000000);
        assert_eq!(args.global.max_concurrency, 5);
        assert_eq!(args.global.limit, 500);
        assert_eq!(args.global.pattern_cache_size, 2000);

        if let Some(Commands::Search {
            pattern,
            language,
            code,
            file,
        }) = args.command
        {
            assert_eq!(pattern, "test");
            assert_eq!(language, "javascript");
            assert_eq!(code, Some("test".to_string()));
            assert_eq!(file, None);
        } else {
            panic!("Expected Search command");
        }
    }

    #[test]
    fn test_commands_parsing() {
        use clap::Parser;

        // Test FileSearch command
        let args = Args::try_parse_from([
            "ast-grep-mcp",
            "file-search",
            "--pattern",
            "console.log",
            "--language",
            "javascript",
            "--path-pattern",
            "**/*.js",
            "--max-results",
            "50",
        ])
        .unwrap();

        if let Some(Commands::FileSearch {
            pattern,
            language,
            path_pattern,
            max_results,
        }) = args.command
        {
            assert_eq!(pattern, "console.log");
            assert_eq!(language, "javascript");
            assert_eq!(path_pattern, "**/*.js");
            assert_eq!(max_results, 50);
        } else {
            panic!("Expected FileSearch command");
        }

        // Test RuleSearch command
        let args = Args::try_parse_from([
            "ast-grep-mcp",
            "rule-search",
            "--rule",
            "/path/to/rule.yaml",
            "--path-pattern",
            "src/**",
            "--max-results",
            "100",
        ])
        .unwrap();

        if let Some(Commands::RuleSearch {
            rule,
            path_pattern,
            max_results,
        }) = args.command
        {
            assert_eq!(rule, PathBuf::from("/path/to/rule.yaml"));
            assert_eq!(path_pattern, Some("src/**".to_string()));
            assert_eq!(max_results, 100);
        } else {
            panic!("Expected RuleSearch command");
        }

        // Test RuleReplace command
        let args = Args::try_parse_from([
            "ast-grep-mcp",
            "rule-replace",
            "--rule",
            "/path/to/rule.yaml",
            "--apply",
            "--summary-only",
        ])
        .unwrap();

        if let Some(Commands::RuleReplace {
            rule,
            path_pattern,
            apply,
            summary_only,
            max_results,
        }) = args.command
        {
            assert_eq!(rule, PathBuf::from("/path/to/rule.yaml"));
            assert_eq!(path_pattern, None);
            assert!(apply);
            assert!(summary_only);
            assert_eq!(max_results, 100); // default
        } else {
            panic!("Expected RuleReplace command");
        }

        // Test GenerateAst command
        let args = Args::try_parse_from([
            "ast-grep-mcp",
            "generate-ast",
            "--language",
            "rust",
            "--file",
            "/path/to/file.rs",
        ])
        .unwrap();

        if let Some(Commands::GenerateAst {
            language,
            code,
            file,
        }) = args.command
        {
            assert_eq!(language, "rust");
            assert_eq!(code, None);
            assert_eq!(file, Some(PathBuf::from("/path/to/file.rs")));
        } else {
            panic!("Expected GenerateAst command");
        }
    }
}
