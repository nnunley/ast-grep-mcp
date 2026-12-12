# ast-grep MCP Server

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![MCP Compatible](https://img.shields.io/badge/MCP-Compatible-blue.svg)](https://modelcontextprotocol.io)
[![Rust](https://img.shields.io/badge/rust-1.90%2B-brightgreen.svg)](https://www.rust-lang.org)

ast-grep-mcp is a Model Context Protocol (MCP) server that gives AI assistants ast-grep's structural code search and rewriting. It matches code by syntax tree instead of text, so one pattern finds every call to a function whatever its arguments or formatting.

## Features

- **Structural search and rewrite.** Patterns are code with holes; `$NAME` matches one node and `$$$NAME` matches zero or more.
- **Reviewable rewrites.** `file_replace` and `rule_replace` preview by default, return a diff per file, and apply exactly the preview you reviewed.
- **Paged results.** `max_results` limits the files per call, and `next_cursor` continues where the call stopped.
- **YAML rules.** Rules express conditions that one pattern cannot: kind, regex, `not`, `any`, `all`, relational rules such as `inside` and `has`, and `constraints`.
- **Project rules.** The server reads rule directories from `sgconfig.yml` and stores the rules you create.
- **Many languages.** `list_languages` returns the names accepted by the `language` parameter.

## Installation

Rust 1.90 or later is required.

Install from GitHub:

```bash
cargo install --git https://github.com/nnunley/ast-grep-mcp
```

Or build from source:

```bash
git clone https://github.com/nnunley/ast-grep-mcp
cd ast-grep-mcp
cargo install --path .
```

Both install the `ast-grep-mcp` binary.

## Configuration

### Claude Desktop

Add the server to the Claude Desktop configuration file:

- macOS: `~/Library/Application Support/Claude/claude_desktop_config.json`
- Windows: `%APPDATA%\Claude\claude_desktop_config.json`

```json
{
  "mcpServers": {
    "ast-grep": {
      "command": "ast-grep-mcp"
    }
  }
}
```

### Other MCP clients

Configure the client to launch `ast-grep-mcp` as a stdio server.

### Command-line options

Run `ast-grep-mcp --help` for the full list.

| Option | Default | Purpose |
| --- | --- | --- |
| `-d`, `--root-dir <PATH>` | current directory | Directory that `path_pattern` resolves against; direct file paths must lie under one. Repeat for several roots. |
| `--max-file-size <BYTES>` | 52428800 (50 MiB) | Skip files larger than this. |
| `--max-concurrency <N>` | 10 | Concurrent file operations. |
| `--limit <N>` | 1000 | Maximum results per search. |
| `--rules-dir <PATH>` | `~/.ast-grep-mcp/rules` | Where `create_rule` stores rules. |
| `--pattern-cache-size <N>` | 1000 | Compiled patterns to cache. |
| `--config <PATH>` | auto-discovered | Path to an `sgconfig.yml`. |

Set `RUST_LOG=debug` for debug logging.

```bash
ast-grep-mcp --root-dir /path/to/project1 --root-dir /path/to/project2
```

### Project configuration (sgconfig.yml)

At startup the server looks for `sgconfig.yml` (or `sgconfig.yaml`) in the first root directory, then in each parent directory. `--config` names a file explicitly. Every rule in the `ruleDirs` listed there becomes available to the rule tools.

```yaml
ruleDirs:
  - ./rules
  - ./team-rules
```

Rule IDs must be unique. When two files define the same ID, `list_rules` keeps the first rule it loads, ignores the rest, and prints a warning to stderr naming both files.

## Tools

The server provides 21 tools.

| Group | Tools |
| --- | --- |
| Pattern search | `search` (code string), `file_search` (files) |
| Pattern rewrite | `replace` (code string), `file_replace` (files) |
| Rules | `rule_search`, `rule_replace`, `validate_rule` |
| Stored rules | `create_rule`, `list_rules`, `get_rule`, `delete_rule` |
| Inspection | `generate_ast`, `validate_pattern`, `explore_patterns`, `list_languages` |
| Refactoring | `analyze_refactoring`, `extract_function`, `refactor`, `validate_refactoring`, `list_refactorings`, `get_refactoring_info` |

The server also offers three prompts: `pattern_help`, `pattern_debug`, and `pattern_optimize`. [TOOL_USAGE_GUIDE.md](TOOL_USAGE_GUIDE.md) describes how to use the tools.

### Searching files

`file_search` takes a `path_pattern`, a `pattern`, and a `language`. `path_pattern` is a file, a directory (searched recursively), or a glob, relative to the project root. A direct file path must lie under a root directory.

```json
{
  "path_pattern": "src/**/*.js",
  "pattern": "console.log($$$ARGS)",
  "language": "javascript",
  "max_results": 20
}
```

`max_results` counts files, not matches. It defaults to 20 and may not exceed 50. Line and column numbers in results start at 0.

When more files remain, the result carries a `next_cursor`. Pass it back unchanged as `cursor`, with the same other parameters:

```json
{
  "path_pattern": "src/**/*.js",
  "pattern": "console.log($$$ARGS)",
  "language": "javascript",
  "cursor": { "last_file_path": "src/util.js", "is_complete": false }
}
```

A result that spans more than 10 files or 50 matches is trimmed to a summary plus the pagination fields. Narrow the pattern or the path, or page with a smaller `max_results`, to see the matches.

`context_lines` (or `context_before` and `context_after`) adds source lines around each match.

### Rewriting files

`file_replace` rewrites files. Captured variables carry into the replacement. By default it previews: it writes nothing, stores the preview, and returns a `preview_id`.

```json
{
  "path_pattern": "src/**/*.js",
  "pattern": "console.log($$$ARGS)",
  "replacement": "logger.debug($$$ARGS)",
  "language": "javascript"
}
```

The workflow has three steps:

1. **Preview.** Run the call above. `dry_run` defaults to `true`. The result reports `files_with_changes`, `total_changes`, and a `preview_id`.
2. **Review.** A client on protocol 2025-06-18 or later receives one resource link per file, `ast-grep://preview/{id}/{n}` (n counts from 0). Read each with `resources/read` to get a unified diff. `ast-grep://preview/{id}` is an index of the files. Older clients receive no links but can read the same URIs, and the result's `summary_results` lists the changes per file.
3. **Apply.** Call again with only the `preview_id`:

   ```json
   { "preview_id": "0f8e2c4a9b7d4e61a3c5d7e9f1b2a3c4" }
   ```

   The server writes exactly the stored preview. If any file changed since the preview, it writes nothing and tells you to preview again. If a write fails, it restores the files already written. Do not combine `preview_id` with other fields, and do not send `dry_run: true` with it.

`dry_run: false` without a `preview_id` rewrites the files at once, with no preview to compare against.

Previews have limits:

- A preview expires after 30 minutes.
- The server keeps at most 32 previews and 64 MiB in total. The oldest go first.
- A page of results stops at 16 MiB of stored file content. The result then has `stopped_at_size_limit: true` and a `next_cursor` for the remaining files.
- A file whose original and rewritten content together exceed 16 MiB is not previewed. The result lists it under `skipped_files`, and applying the preview does not write it. To rewrite such a file, call again with `dry_run: false` and its path as `path_pattern`.

`max_results` limits the files processed per call (default 10000). `summary_only`, `include_samples`, and `max_samples` shrink the response for large rewrites.

`rule_replace` previews and applies the same way, using a YAML rule's `fix` field.

### Matching options

`strictness` sets how closely code must follow the pattern:

| Level | Behavior |
| --- | --- |
| `smart` (default) | Skips unnamed nodes (punctuation such as a trailing comma) and comments in the code. |
| `cst` | Requires every node, including punctuation and comments. |
| `ast` | Skips unnamed nodes but not comments. |
| `relaxed` | Skips unnamed nodes and comments. |
| `signature` | Like `relaxed`, and also ignores identifier and literal text, comparing node kinds only. |

When rewriting, levels other than `smart` and `cst` can leave trailing punctuation from the match in place. Preview first.

A pattern must parse as one syntax node. A fragment that does not parse alone, such as a method, needs surrounding code and a `selector` naming the node kind to match:

```json
{
  "pattern": "class A { foo() { $$$BODY } }",
  "selector": "method_definition",
  "language": "javascript"
}
```

`context` supplies the surrounding code in place of `pattern` when `selector` is set. Use `generate_ast` to find node kinds. Code inside a macro call (Rust `assert_eq!`, `vec!`) matches only a pattern that includes the macro call.

### Writing valid replacements

ast-grep replaces text literally. It does not insert commas, reorder fields, or check syntax, so write each replacement as valid code in full:

```text
pattern:     Point { x: $X, y: $Y }
replacement: Point { x: $X, y: $Y, z: 0 }     valid; the comma is explicit
replacement: Point { x: $X, y: $Y z: 0 }      invalid; the comma is missing
```

In a Rust struct literal, put new fields before `..Default::default()`.

## Pattern examples

A metavariable matches a whole node: `$NAME` matches one, `$$$NAME` matches zero or more. `$_` matches any one node without capturing it.

```javascript
console.log($$$ARGS)                          // calls with any arguments
function $NAME($$$PARAMS) { $$$BODY }         // function declarations
import $NAME from $MODULE                     // default imports
```

```rust
fn $NAME($$$PARAMS) -> $RET { $$$BODY }       // functions with a return type
println!($$$ARGS)                             // println! calls
match $EXPR { $$$ARMS }                       // match expressions
```

```python
def $NAME($$$PARAMS): $$$BODY                 # function definitions
class $NAME($PARENT): $$$BODY                 # classes with one base
```

`$PARAMS` without the triple dollar matches exactly one parameter. Use `$$$PARAMS` for any number.

## Rules

A rule is YAML with `id`, `language`, and `rule` fields, plus optional `message`, `severity`, and `fix`:

```yaml
id: var-to-const
language: javascript
rule:
  pattern: var $NAME = $VALUE;
fix: const $NAME = $VALUE;
```

A rule's `fix` replaces the whole matched node, so a statement pattern that ends in `;` needs a `fix` that ends in `;` too.

Rules follow ast-grep's own semantics. The `rule` field accepts `pattern`, `kind`, `regex`, `not`, `any`, `all`, `inside`, `has`, `follows`, and `precedes`, and relational keys can sit beside `pattern`. A `fix` may use `$NAME` and `$$$NAME`. `constraints` limit what a metavariable may match:

```yaml
id: log-in-function
language: javascript
rule:
  pattern: console.log($ARG)
  inside:
    kind: function_declaration
    stopBy: end
constraints:
  ARG:
    kind: string
```

`has` and `inside` look only at the direct child or parent unless you add `stopBy: end`. A rule runs only on files of its `language`, and honours its `files` and `ignores` globs.

A rule is checked strictly, with ast-grep's error messages: `id` and `language` are required and unknown keys are rejected. A rule with `severity: off` makes `rule_search` and `rule_replace` return an error. Check a rule with `validate_rule` before using it with `rule_search` or `rule_replace`. [examples/README.md](examples/README.md) shows each tool call.

`create_rule` stores a rule under its `id` in the rules directory. `list_rules`, `get_rule`, and `delete_rule` manage stored rules. A rule without `severity` lists as `hint`, ast-grep's default. `list_rules` includes a stored file that fails to parse, with its error, and `get_rule` returns the rule as ast-grep parses it, plus an `error` for a broken file.

## Command-line testing

The binary also runs one-off commands, which test a pattern without an MCP client:

```bash
ast-grep-mcp search --pattern 'console.log($X)' --language javascript --code "console.log(1)"
ast-grep-mcp file-search --pattern 'fn $NAME($$$ARGS)' --language rust --path-pattern 'src/**/*.rs'
ast-grep-mcp generate-ast --language javascript --code "function test() {}"
```

`rule-search`, `rule-replace`, and `analyze-refactoring` are also available. Running `ast-grep-mcp` alone, or `ast-grep-mcp serve`, starts the MCP server.

## Known limitations

- Searching JavaScript or CSS embedded in HTML or Vue files is not supported. Search such files with the host language.

[docs/ROADMAP.md](docs/ROADMAP.md) lists these and the other open work, in priority order.

## Development

```bash
cargo test
cargo clippy
cargo fmt
RUST_LOG=debug cargo run
```

## Contributing

1. Fork the repository.
2. Create a feature branch.
3. Add tests for new behavior.
4. Run `cargo test` and confirm every test passes.
5. Open a pull request.

## License

MIT. See [LICENSE](LICENSE).

## Related projects

- [ast-grep](https://github.com/ast-grep/ast-grep), the core library
- [Model Context Protocol](https://modelcontextprotocol.io), the protocol specification
