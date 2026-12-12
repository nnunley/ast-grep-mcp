# Roadmap

What still needs work in ast-grep-mcp, in priority order. Each item names the
evidence for it. This replaces the roadmap that used to live in the README.

The aim is unchanged: a few simple, predictable tools that coding agents rely
on, rather than "smart" features that duplicate what the model already does.

## 1. Correctness

These make the server do something other than what it says.

- **Rule `constraints` are ignored.** A rule's `constraints` field has no effect
  on matching. *In progress.*
- **Relational keys beside `pattern` are ignored.** `inside`, `has`, `follows`
  and `precedes` written in the same rule object as `pattern` have no effect;
  they work only inside `all`. ast-grep applies them together. *In progress.*
- **A rule `fix` drops a trailing `;`** unless the `fix` text includes it.
  Investigate whether this is the server or ast-grep's match-length behaviour
  (the same upstream bug leaves `bar(),)` when rewriting `foo(a,)` at the
  `ast`, `relaxed` and `signature` strictness levels).
- **Deep files are skipped silently.** The directory walk stops at depth 10
  (`src/search.rs`, `max_depth(10)`), so a glob or directory search misses
  anything deeper and says nothing.
- **A pattern that doesn't parse reports "No matches".** For example
  `function (` should return an error that says the pattern is invalid.

## 2. Decide

- **Language injection.** `src/language_injection.rs` exists but nothing calls
  it, so searching JavaScript inside HTML or CSS inside HTML does not work.
  Either wire it into search and replace, with tests for script tags with
  attributes, or delete the module. Wiring it up is worth it only if agents
  search embedded code often.
- **`find_usage`** (where a symbol is defined, imported and called). A
  `file_search` per language covers most of this today. Build it only if
  agents keep asking for it.

## 3. Robustness and performance

From the review of resource-backed previews (December 2026), deferred as not
affecting what gets written to files.

- The preview store copies a whole preview (up to 16 MiB) on every resource
  read, every apply, and to build links. Store `Arc<Preview>`, and build links
  from the page the dry run already holds, which also covers a preview evicted
  before its response is sent.
- Diffs are computed synchronously inside the async handler, with no time
  limit. Use `similar`'s timeout and `spawn_blocking`.
- `resources/list` returns every file of every live preview in one response.
  Page it, or list one index resource per preview.
- `rule_replace` counts nested matches that it then doesn't write, so its
  change counts can be too high. The diff shows the truth.
- `file_replace` and `rule_replace` each carry a copy of the size-budget loop.
  Fold it into `PreviewPage`.
- `file_replace` ignores `summary_only` and never fills `file_results`.
- Large codebases (over 10,000 files): the file walk is sequential. Measure
  before optimising.

## 4. Cleanup

- Remove the unused dependencies `async-trait`, `base64` and `flate2`.
- 13 tests are ignored, including `extract_method`. Fix or delete each.
- `RMCP_UPGRADE_PLAN.md` describes an upgrade long since done.
  `TOOL_REMOVAL_PLAN.md` and `ROADMAP_ANALYSIS.md` predate the current tool
  set. Delete them, or fold anything still useful into this file.

## Done

From the old README roadmap:

- **`validate_pattern`**: a tool that tests a pattern against sample code.
- **`preview_changes`**: covered by `file_replace` and `rule_replace` dry runs,
  which return a `preview_id` and a diff per file, applied exactly with
  `preview_id`.
- **Better error messages**: invalid patterns, unsupported languages and
  out-of-root paths now say what to do next. The unparseable-pattern case
  above remains.
- **Paging**: `next_cursor` no longer skips a file at each page boundary.

Not planned: pattern performance profiling and progress reporting for batch
operations. Nothing so far shows agents need them.
