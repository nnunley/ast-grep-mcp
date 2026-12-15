# Rule Examples

This directory holds example ast-grep rules and sample code for trying the rule tools of ast-grep-mcp. The tool calls below use `path_pattern` values relative to the project root, so start the server from the repository root (the default root directory).

## Files

- `rule_demo.js`: JavaScript with `var` declarations and `console` calls for the rules to match.
- `modernize_js.yaml`: converts `var` to `const`.
- `replace_console_log.yaml`: converts `console.log` to `console.debug`.
- `composite_rule.yaml`: matches any of several `console` methods with `any`.
- `rules/`: more rules, including `var-to-let.yaml`, `console-to-logger.yaml`, `no-any-type.yaml`, and `rust-unwrap-safety.yaml`. Each is a complete rule file; read one before relying on it, because some are illustrative.
- `rule_management_example.md`: creating, listing, and reusing stored rules.
- `test-files/`: sample JavaScript, TypeScript, Python, and Rust sources.

The `.rs` files in this directory are small Rust programs that exercise the library.

## Trying a rule

### 1. Validate

`validate_rule` checks that a rule parses and, given `test_code`, reports what it matches.

```json
{
  "rule_config": "id: test\nlanguage: javascript\nrule:\n  pattern: \"console.log($ARG)\"",
  "test_code": "console.log('hello');"
}
```

### 2. Search

`rule_search` finds matches in files.

```json
{
  "rule_config": "id: find-console-log\nlanguage: javascript\nmessage: \"Found console.log usage\"\nseverity: warning\nrule:\n  pattern: \"console.log($ARG)\"",
  "path_pattern": "examples/**/*.js"
}
```

### 3. Preview and apply a rewrite

`rule_replace` needs a rule with a `fix` field. It previews by default: it writes nothing and returns a `preview_id`.

```json
{
  "rule_config": "id: modernize-var\nlanguage: javascript\nmessage: \"Modernize var to const\"\nrule:\n  pattern: \"var $NAME = $VALUE;\"\nfix: \"const $NAME = $VALUE;\"",
  "path_pattern": "examples/**/*.js"
}
```

Review the diff for each file by reading its resource link, `ast-grep://preview/{id}/{n}` (clients on protocol 2025-06-18 or later receive these links). Then apply exactly that preview:

```json
{ "preview_id": "0f8e2c4a9b7d4e61a3c5d7e9f1b2a3c4" }
```

If any file changed since the preview, nothing is written. A preview expires after 30 minutes.

## Rule format

### YAML

```yaml
id: unique-rule-identifier
language: javascript
message: "What the rule found"
severity: warning  # hint (the default), info, warning, error, or off
rule:
  pattern: "console.log($ARG)"
fix: "console.debug($ARG)"  # optional; required by rule_replace
```

### JSON

```json
{
  "id": "unique-rule-identifier",
  "language": "javascript",
  "message": "What the rule found",
  "severity": "warning",
  "rule": { "pattern": "console.log($ARG)" },
  "fix": "console.debug($ARG)"
}
```

### Composite rule

```yaml
id: find-any-console
language: javascript
message: "Found console method usage"
rule:
  any:
    - pattern: "console.log($ARG)"
    - pattern: "console.error($ARG)"
    - pattern: "console.warn($ARG)"
```

### Relational rule

`inside`, `has`, `follows`, and `precedes` can sit beside `pattern`. `has` and `inside` look only at the direct child or parent unless you add `stopBy: end`:

```yaml
id: log-in-function
language: javascript
rule:
  pattern: "console.log($ARG)"
  inside:
    kind: function_declaration
    stopBy: end
```

### Constraints

`constraints` limit what a metavariable may match. This rule finds only `console.log` calls whose argument is a string:

```yaml
id: log-string
language: javascript
rule:
  pattern: "console.log($ARG)"
constraints:
  ARG:
    kind: string
```

## Supported rule features

- Rule fields: `pattern`, `kind`, `regex`, `not`, `any`, `all`, `inside`, `has`, `follows`, `precedes`, plus `constraints` and `transform`.
- Rule files in YAML or JSON.
- Variables: `$NAME` matches one node; a `fix` may use `$NAME` and `$$$NAME`.
- A `fix` replaces the whole matched node. A statement pattern ending in `;` needs a `fix` ending in `;`.
- A rule runs only on files of its `language`, and honours its `files` and `ignores` globs.
- Rules are checked strictly with ast-grep's error messages: `id` and `language` are required and unknown keys are rejected.
- `severity: off` makes `rule_search` and `rule_replace` return an error.

## Pattern syntax

- `$NAME` matches one node.
- `$$$NAME` matches zero or more nodes, such as statements or arguments.
- `$_` matches any one node without capturing it.
- Other text matches itself.

For more, see the [ast-grep pattern guide](https://ast-grep.github.io/guide/pattern-syntax.html).
