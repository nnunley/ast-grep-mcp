# Tool Usage Guide

This guide shows an MCP client, human or LLM, how to use each ast-grep-mcp tool. Examples show each tool's name followed by its arguments.

## Quick reference

| Task | Tool |
| --- | --- |
| Try a pattern on a code string | `search`, `validate_pattern` |
| Find code in files | `file_search` |
| Try a rewrite on a code string | `replace` |
| Rewrite files | `file_replace` |
| Match with conditions one pattern cannot express | `rule_search`, `rule_replace`, `validate_rule` |
| Keep rules for reuse | `create_rule`, `list_rules`, `get_rule`, `delete_rule` |
| Inspect code and languages | `generate_ast`, `list_languages`, `explore_patterns` |
| Extract and restructure code | `analyze_refactoring`, `extract_function`, `refactor`, `validate_refactoring`, `list_refactorings`, `get_refactoring_info` |

## Pattern syntax

A pattern is code with holes. It must parse as one syntax node in the target language.

- **Literal code** matches itself: `console.log("hello")`.
- **`$NAME`** matches exactly one node: `console.log($MSG)` matches a call with one argument.
- **`$$$NAME`** matches zero or more nodes: `console.log($$$ARGS)` matches a call with any number of arguments.
- **`$_`** matches any one node without capturing it.

Reusing a name, as in `$A == $A`, requires both nodes to be identical. A captured variable carries into a replacement.

Code inside a macro call (Rust `assert_eq!`, `vec!`) matches only a pattern that includes the macro call.

### Common patterns

JavaScript and TypeScript:

```javascript
function $NAME($$$PARAMS) { $$$BODY }
$OBJ.$METHOD($$$ARGS)
const $VAR = $VALUE
import $NAME from $MODULE
class $NAME extends $PARENT { $$$BODY }
```

Python:

```python
def $NAME($$$PARAMS): $$$BODY
class $NAME($PARENT): $$$BODY
from $MODULE import $IMPORTS
$VAR = $VALUE
```

Rust:

```rust
fn $NAME($$$PARAMS) -> $RET { $$$BODY }
struct $NAME { $$$FIELDS }
impl $TRAIT for $TYPE { $$$METHODS }
```

`$PARAMS` without the triple dollar matches exactly one parameter, so `function $NAME($PARAMS) { $$$BODY }` misses `function f(a, b) {}`.

### Fragments that do not parse alone

A method or an object property is not a standalone node. Wrap it in enough code to parse, and set `selector` to the node kind to match:

```json
{
  "pattern": "class A { foo() { $$$BODY } }",
  "selector": "method_definition",
  "language": "javascript"
}
```

`context` supplies the surrounding code in place of `pattern` when `selector` is set. `generate_ast` shows the node kinds.

### Strictness

`strictness` sets how closely code must follow the pattern.

| Level | Behavior |
| --- | --- |
| `smart` (default) | Skips unnamed nodes (punctuation such as a trailing comma) and comments in the code. |
| `cst` | Requires every node, including punctuation and comments. |
| `ast` | Skips unnamed nodes but not comments. |
| `relaxed` | Skips unnamed nodes and comments. |
| `signature` | Like `relaxed`, and also ignores identifier and literal text, comparing node kinds only. |

When rewriting, levels other than `smart` and `cst` can leave trailing punctuation from the match in place. Preview first.

## Workflows

### Explore

Learn the language names:

```json
{ "tool": "list_languages" }
```

See how code parses:

```json
{
  "tool": "generate_ast",
  "arguments": { "code": "function example() { return 42; }", "language": "javascript" }
}
```

Try a pattern on that code:

```json
{
  "tool": "search",
  "arguments": {
    "code": "function example() { return 42; }",
    "pattern": "function $NAME() { $$$BODY }",
    "language": "javascript"
  }
}
```

`validate_pattern` checks that a pattern parses and, given `test_code`, says whether it matches and why not.

### Search files

`path_pattern` is a file, a directory (searched recursively), or a glob, relative to the project root.

```json
{
  "tool": "file_search",
  "arguments": {
    "path_pattern": "src/**/*.{ts,tsx}",
    "pattern": "function $NAME($$$PARAMS) { $$$BODY }",
    "language": "typescript",
    "context_lines": 2
  }
}
```

`context_lines` adds source lines before and after each match; `context_before` and `context_after` set the two sides separately. Line and column numbers in results start at 0.

### Rewrite files

Rewriting takes three steps: preview, review, apply.

**1. Preview.** `file_replace` previews by default (`dry_run` is `true`). It writes nothing and returns a `preview_id`.

```json
{
  "tool": "file_replace",
  "arguments": {
    "path_pattern": "**/*.js",
    "pattern": "console.log($$$ARGS)",
    "replacement": "logger.info($$$ARGS)",
    "language": "javascript"
  }
}
```

**2. Review.** For a client on protocol 2025-06-18 or later, the result links one resource per file, `ast-grep://preview/{id}/{n}` (n counts from 0). Read each with `resources/read` to get a unified diff. `ast-grep://preview/{id}` is an index of the files. For other clients, read the same URIs directly if the client supports resources; otherwise rely on `summary_results`, which lists the changes per file.

**3. Apply.** Call again with only the `preview_id`:

```json
{
  "tool": "file_replace",
  "arguments": { "preview_id": "0f8e2c4a9b7d4e61a3c5d7e9f1b2a3c4" }
}
```

The server writes exactly the preview you read. If any file changed since, it writes nothing; run the dry run again. Do not combine `preview_id` with other fields, and do not send `dry_run: true` with it. `rule_replace` works the same way.

Limits on previews:

- A preview expires after 30 minutes.
- The server keeps at most 32 previews and 64 MiB in total, discarding the oldest first.
- A page stops at 16 MiB of stored file content. The result then has `stopped_at_size_limit: true` and a `next_cursor`.
- A file larger than that (original plus rewritten content) is listed under `skipped_files` and is not written by the apply. Rewrite it with `dry_run: false` and its path as `path_pattern`.

`dry_run: false` without a `preview_id` rewrites at once, with nothing to compare against. Use it only for files too large to preview.

To try a rewrite on a sample first, use `replace`:

```json
{
  "tool": "replace",
  "arguments": {
    "code": "console.log('debug message')",
    "pattern": "console.log($MSG)",
    "replacement": "console.debug($MSG)",
    "language": "javascript"
  }
}
```

ast-grep replaces text literally. It adds no commas, reorders no fields, and checks no syntax; write each replacement as valid code.

For large rewrites, `summary_only: true` returns change counts per file, `include_samples: true` adds the first few changes per file, and `max_samples` sets how many (default 3).

### Page through results

`max_results` counts files per call. It defaults to 20 for `file_search` (maximum 50) and to 10000 for the replace tools. When more files remain, the result has a `next_cursor`. Pass it back as `cursor`, with the other arguments unchanged:

```json
{
  "tool": "file_search",
  "arguments": {
    "path_pattern": "**/*.js",
    "pattern": "console.log($$$ARGS)",
    "language": "javascript",
    "cursor": { "last_file_path": "src/util.js", "is_complete": false }
  }
}
```

A `file_search` result that spans more than 10 files or 50 matches is trimmed to a summary plus the pagination fields. Narrow the pattern or path, or lower `max_results`, to see the matches.

### Use rules

A rule is YAML. It needs `id`, `language`, and `rule`; `fix` makes it a rewrite.

```yaml
id: var-to-const
language: javascript
rule:
  pattern: var $NAME = $VALUE;
fix: const $NAME = $VALUE;
```

A rule's `fix` replaces the whole matched node, so a statement pattern that ends in `;` needs a `fix` that ends in `;`. A `fix` may use `$NAME` and `$$$NAME` variables.

Rules follow ast-grep's own semantics. `rule` accepts `pattern`, `kind`, `regex`, `not`, `any`, `all`, `inside`, `has`, `follows`, and `precedes`, and relational keys can sit beside `pattern`. `constraints` limit what a metavariable may match:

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

A rule is checked strictly, with ast-grep's error messages: `id` and `language` are required and unknown keys are rejected. A rule with `severity: off` makes `rule_search` and `rule_replace` return an error.

Check the rule first:

```json
{
  "tool": "validate_rule",
  "arguments": {
    "rule_config": "id: var-to-const\nlanguage: javascript\nrule:\n  pattern: var $NAME = $VALUE;\nfix: const $NAME = $VALUE;",
    "test_code": "var x = 1;"
  }
}
```

Then run it with `rule_search` or `rule_replace`, passing the YAML as `rule_config`. `path_pattern` is optional; without it the rule covers every file under the project root.

`create_rule` stores a rule under its `id` (set `overwrite: true` to replace one). `list_rules` filters by `language` and `severity` and lists a stored file that fails to parse with its error; a rule without `severity` lists as `hint`. `get_rule` returns the rule as ast-grep parses it, plus an `error` for a broken file, and `delete_rule` removes it. The server also loads rules from the `ruleDirs` of an `sgconfig.yml`.

## Best practices

1. **Start small.** Test a pattern with `search` on a sample, and use `generate_ast` to see the real structure.
2. **Preview before applying.** Read every diff before sending the `preview_id`.
3. **Use `context_lines`** to judge matches before rewriting them.
4. **Page large jobs.** Lower `max_results` and follow `next_cursor`.
5. **Take language names from `list_languages`.** Write `typescript`, not `ts`.

## Common pitfalls

| Problem | Fix |
| --- | --- |
| A pattern matches nothing | Run `generate_ast` on the target and compare its structure with the pattern. |
| `$PARAMS` or `$ARGS` misses calls with several items | Use `$$$PARAMS` or `$$$ARGS`. |
| A fragment fails to parse | Wrap it in surrounding code and set `selector`. |
| The wrong language gives no matches | Pass the language name `list_languages` returns. |
| Large files are skipped | Raise `max_file_size` (bytes; the default is 50 MiB). |
| The rewrite leaves invalid code | Include punctuation in the replacement and preview first. |
| JavaScript or CSS inside HTML is not found | Embedded languages are not supported. |

## Examples by use case

Find hardcoded passwords in Python:

```json
{
  "tool": "file_search",
  "arguments": {
    "path_pattern": "**/*.py",
    "pattern": "password = \"$PASS\"",
    "language": "python"
  }
}
```

Find SQL calls to review for injection:

```json
{
  "tool": "file_search",
  "arguments": {
    "path_pattern": "**/*.js",
    "pattern": "query($SQL)",
    "language": "javascript"
  }
}
```

Migrate a deprecated API (preview):

```json
{
  "tool": "file_replace",
  "arguments": {
    "path_pattern": "**/*.js",
    "pattern": "oldAPI.$METHOD($$$ARGS)",
    "replacement": "newAPI.$METHOD($$$ARGS)",
    "language": "javascript"
  }
}
```
