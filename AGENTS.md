# AGENTS.md

## Overview

This repo contains the RVC CLI for managing data pipeline steps, their dependencies, and cached outputs. The tool is written in Rust and uses YAML configuration (`rvc.yaml`) plus a lockfile (`rvc.lock`) to track state.

## Think Before writing code

- ask for clarifications before making assumptions
- always pick the simplest approach
- once a strategy is established, consider whether there is a simpler way
- prefer fewer, simple changes
- write tests that encode the behaviour first, your approach should make the tests succeed

## After writing code

- stop, think whether a simpler approach is now clear
- if it can be rewritten in a simpler way, do it
- check the original instructions and ensure you are only making changes according to your instructions, don't improve adjacent code
- cleanup after yourself, delete unused variables, functions, code paths

## Style Guidelines

- Keep code simple, explicit, and legible.
- Prefer straightforward, terse wording in documentation and comments.
- Documentation should explain intent and behaviour, not just restate code.
- Favour readability over clever abstractions.
- Use British English

## Testing Guidelines

- Default to end-to-end tests that validate behaviour through the CLI.
- Avoid unit tests that mirror internal implementation details unless necessary.
- When adding tests, prioritize coverage of real-world workflows.
- Tests live in `tests/` and must be self-contained: generate any data they need locally, never fetch from the network or depend on external services.
- Tests must never open external UI apps (browser windows, GUI tools). Use environment guards (e.g. `RVC_NO_OPEN=1`) in test command helpers.
- **Test this project's behaviour, not third-party library internals.** If a code path only fails when a well-maintained dependency (serde, git2, tokio, etc.) malfunctions, don't write a test for it — that's the library's job. Focus coverage effort on logic *we* control: pipeline semantics, staleness rules, metric diffing, output formatting.
- **Test inputs and outputs, not implementation.** Assert what the CLI produces (exit code, stdout, files on disk) given a specific configuration and file state. Don't assert internal data structures, call counts, or execution order unless that order is part of the contract (e.g. topological execution). Tests should survive refactors that change *how* something works without changing *what* it does.
- **Don't chase coverage of error-wrapping boilerplate.** Lines that only convert an IO error into `RvcError::FileRead { path, source }` aren't worth testing — they're a one-line mapping. Pursue coverage of decision logic and branches that affect user-visible behaviour.

### Test file organisation

Test files are organised by **behavioural domain**, not by CLI command. A test belongs in the file that matches the invariant it verifies, regardless of which subcommand (`run`, `status`, `dag`) is used to observe it.

Current file layout and ownership:

| File                                | Domain                            | What goes here                                                                                                                                                                                                                        |
| ----------------------------------- | --------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `e2e_dag_properties.rs`             | DAG structure and execution       | Graph topology, staleness triggers, upstream propagation, content-addressed skipping, error handling & partial state, target filtering & scope, dry run, execution scheduling (parallel/sequential), DAG rendering, caching behaviour |
| `e2e_cli_app.rs`                    | CLI flag handling                 | Argument validation, mutually-exclusive flag rejection, basic smoke tests that multiple commands work together                                                                                                                        |
| `e2e_metrics.rs`                    | Metric parsing & display          | Metric format detection, label filters, edge cases in metric rendering                                                                                                                                                                |
| `e2e_metrics_formats.rs`            | Metric output formats             | Plain/JSON/YAML/markdown output for metrics and diffs                                                                                                                                                                                 |
| `e2e_metrics_jsonschema.rs`         | Metric schema validation          | JSON/YAML output conforms to published schemas                                                                                                                                                                                        |
| `e2e_hist_timeseries_formatting.rs` | Histogram & timeseries formatting | Summary views, resampling, diff formatting for these metric kinds                                                                                                                                                                     |
| `e2e_plots.rs`                      | Plot generation                   | Vega-Lite specs, HTML output, live mode, template structure                                                                                                                                                                           |
| `e2e_status_format.rs`              | Status output formats             | JSON/YAML/plain status rendering, pushed state, symbols                                                                                                                                                                               |
| `e2e_cache_status.rs`               | Cache status reporting            | Cache status JSON schema, selectors, manifest expansion, pushed state                                                                                                                                                                 |
| `e2e_cache_clean.rs`                | Cache cleanup                     | Dry run, ref-aware retention, verbose output                                                                                                                                                                                          |
| `e2e_remote.rs`                     | Remote push/pull                  | S3 interaction, etag handling, selectors, dry run                                                                                                                                                                                     |
| `e2e_git_diff.rs`                   | Git ref diffing                   | Default targets, branch detection, nested config paths                                                                                                                                                                                |

Rules for placing and maintaining tests:

1. **Place by invariant, not by command.** A test that verifies "changing an input makes downstream stale" belongs in `e2e_dag_properties.rs` even though it uses `rvc status` to observe the result.

2. **Don't scatter related tests.** If a behaviour is already covered in a file, add new edge cases for that behaviour to the same file, in the same section. Don't create a new file for a variant of an existing concern.

3. **Keep `e2e_dag_properties.rs` sections stable.** New DAG-related tests should be added to the appropriate numbered section (see the file header for the section index). Add a new section only when the concern is genuinely distinct from all existing ones.

4. **Keep `e2e_cli_app.rs` minimal.** It should only contain tests about CLI argument parsing and flag validation. If a test exercises pipeline behaviour, it belongs in `e2e_dag_properties.rs` even if the trigger is a CLI flag like `--force` or `--no-parallel`.

5. **One test, one invariant.** Each test should verify a single behavioural property. Avoid "kitchen sink" tests that check five unrelated things in sequence — they make failures hard to diagnose and the test name meaningless.

6. **Name tests by what they prove.** Use `dag_<property>` for DAG tests (e.g. `dag_staleness_param_changed`, `dag_rerun_same_output_skips_downstream`). The name should describe the expected behaviour, not the setup.

## Examples

- Standalone example pipelines live in `example/` (e.g. `example/basic/`, `example/titanic/`).
- Examples are independent of the rvc source code and test suite. They are illustrative, meant to be run manually by users.
- Do not add test-only pipelines to `example/`. Tests that need a pipeline should build it in a temp dir inside `tests/`.

## Workflow

- When in agent mode, always compile the final result so that we can use it right away.

## Build & Development Commands

This is a Rust project distributed as a Python wheel via maturin. Use `just` recipes for all common tasks.

- **`just dev`** — compile and install the binary into the local venv (`maturin develop --release`). Run this once after cloning or after code changes. After this, `uv run rvc` uses the installed binary without recompiling.
- **`just`** (default) — run all CI checks: clippy + tests.
- **`just check`** — run `cargo clippy --all-targets -- -D warnings`.
- **`just test`** — run `cargo test`.
- **`just coverage`** — run tests and print per-file line coverage summary.
- **`just coverage-report`** — same but with the per-file table at the end.
- **`just coverage-html`** — generate a browseable HTML report in `target/llvm-cov/html/`.
- **`just build`** — build a distributable wheel in `dist/` via `maturin build --release`.

Do **not** use bare `cargo build` for release artefacts — the wheel is the distribution mechanism. `cargo build` / `cargo clippy` / `cargo test` are fine for development iteration, but `just dev` is needed to make `uv run rvc` work.

Do **not** use `uv run rvc` to test changes without running `just dev` first — `uv run` will trigger a full maturin rebuild on every invocation otherwise.

### Versioning

The project uses calendar versioning (`YYYY.MM.num[-devN]`). Versions are bumped simultaneously in `Cargo.toml` and `pyproject.toml` via `bump-my-version`.

- **`just pre-release`** — bump the dev version (`dev0 → dev1`, or create a new dev version from a stable release).
- **`just release`** — promote to stable (drop the `-dev` suffix), or bump `num` if already stable.

### Use libraries for solved problems

- If a well-maintained crate exists for a task (hashing, reflinking, CLI tables, etc.), prefer it over hand-rolling. The bar for writing custom infrastructure is high: the library must be missing, unmaintained, or dragging in unacceptable weight.
- Before adding platform-specific `unsafe` code, check for a crate that already handles it (e.g. `reflink-copy` instead of raw `libc::clonefile`).
- Before building a mini-framework (builder pattern, registry, trait hierarchy), ask whether a plain function would do.

### Don't duplicate logic across output formats

- When the same data must be rendered in multiple formats (terminal, markdown, JSON, YAML), factor the _data assembly_ into a shared path and keep only the _serialisation_ format-specific. Two functions that compute the same deltas, iterate the same samples, and build the same column lists but differ only in `push_str` vs `builder.push_record` are a maintenance hazard.
- The pattern to follow: one function produces a format-neutral intermediate (e.g. a `Vec<Row>`), then thin format functions consume it.

### Metrics diff pipeline contract

- Keep metrics diffing as a strict 3-stage pipeline: **load** (refs/working tree), **compute** (format-neutral diff model), **render** (plain/markdown/JSON/YAML).
- Diff computation must have a single entry path. In the current code, that path is `compute_metric_diffs()` + `build_multi_ref_table()` in `src/app/metrics.rs`.
- Renderers must be serialization-only. They may not resample, recompute deltas, or rebuild comparison tables.
- If a new output format is added, it must consume the existing format-neutral diff model; do not add a parallel diff implementation.
- Any behaviour differences (2-way vs multi-way defaults, mixed-kind fallback, per-kind table shape) must be explicitly documented in code comments near the decision point and covered by e2e tests.

### One concept, one place

- Avoid parallel implementations of the same idea. If `Dag::build()` already constructs `Vec<Step>` from config, don't also have a free `load_steps()` that does the same thing.
- If a helper exists in two variants (e.g. `from_str` and `load_from_str`), collapse them unless there's a concrete reason for both.
- Shared data types should be defined once and imported, not re-derived in each module.

### Keep match arms short

- Large `match` expressions with >5 structurally similar arms (common in format dispatch) are a sign that the variants should be handled through a shared helper, a trait, or by restructuring the data so the match isn't needed.
- If you see yourself copy-pasting a match arm and changing one word, stop and extract.

### Generic over copy-paste for algorithm dispatch

- When code is identical except for a type parameter (e.g. three hash algorithm branches that differ only in the hasher), use generics or trait objects. Copy-pasting the loop 3 times is not acceptable.

### Error strategy is layered

- Domain modules (`config`, `dag`, `executor`, `hash`, `lock`, `step`, `metrics`) use `RvcError` / `crate::error::Result`.
- Orchestration layer (`app/`) uses `anyhow::Result` to add context and convert freely.
- Do not mix: domain code should not depend on `anyhow`; app code should not create `RvcError` variants.

### No dead code or speculative design

- Don't add types, traits, or fields that nothing uses yet (e.g. unused `Subgraph` in a builder). YAGNI applies strictly.
- If a feature is removed, delete its supporting code in the same change.

### Keep the dependency graph lean

- Before adding a dependency, check if an existing one already covers the need.
- Full-feature flags (e.g. `tokio = { features = ["full"] }`) should be narrowed to what's actually used when practical.

### Plot rendering consistency rules

- **Do not regress established plot layouts without explicit user approval.** If a user asks for fixes on top of an existing layout (e.g. faceted/vertical histogram design), preserve that design and make surgical changes instead of replacing chart structure.

- Keep plots responsive through CSS scaling of the rendered SVG (`width: 100%`) rather than Vega autosize hacks that can produce zero-width charts.
- Use a small, consistent typography scale across plots. Avoid ad-hoc per-chart font sizes.
- Prefer metric-only chart titles in plot headers (no `step:` prefix, no extra `— column` suffix when redundant).
- Flat metric plots should use a wrappable grid with a stable default column count (currently 3), and each panel height should be proportional to the number of rows (refs) shown in that panel.
- Histogram x-axis tick labels should remain horizontal (no 45° labels) unless there is an explicit readability reason.
- Remove redundant wording like `Ref` in axis/header/legend titles when the meaning is already obvious.
- Keep chart structure in Vega-Lite templates under `src/templates/`; do not inline full chart specs in Rust code. Rust should prepare data/models and populate template fields (data values, titles, scales, axis labels/ticks, ordering).
- Any change to plot layout/typography/title conventions must be covered by e2e checks in `tests/e2e_plots.rs`.

## Architecture

High-level module boundaries:

- `src/main.rs`: minimal entrypoint (CLI parse + dispatch into app layer).
- `src/app/`: CLI orchestration by command:
  - `mod.rs`: top-level dispatch
  - `shared.rs`: shared helpers (ref resolution, metric loading, step filtering)
  - `status.rs`: status command flow
  - `pipeline.rs`: run command flow
  - `dag.rs`: DAG command flow
  - `metrics.rs`: metrics command flow
  - `plots.rs`: plots command flow (index.html/spec files, live mode)
- `src/config.rs`: YAML parsing, variable interpolation, validated runtime config.
- `src/dag.rs`: dependency graph computation and DAG rendering inputs.
- `src/executor.rs`: step execution, caching hooks, status rendering.
- `src/metrics.rs` + `src/metrics/`:
  - `types.rs`: metric domain types/format detection
  - `parse.rs`: JSON/NDJSON/YAML/CSV parsing
  - `format.rs`: single-metric rendering/serialization (plain, markdown, JSON)
  - `diff.rs`: multi-way resampling, alignment, delta computation
- `src/plots.rs`: Vega-Lite chart generation and HTML rendering (uses templates from `src/templates/`).
- `src/git.rs`: git/ref utilities for diff baselines.
- `src/lock.rs`: lockfile model and persistence.
- `src/hash.rs`: hashing and file/directory fingerprinting.
- `src/gitignore.rs`: managed `.gitignore` section updates.

Design principles:

- Keep command orchestration in `app/`; keep domain logic in dedicated modules.
- Prefer deterministic behaviour for graph traversal and rendering.
- Default to end-to-end tests for behaviour and regressions.
- Keep functions explicit and single-purpose over clever abstraction.

## Known Technical Debt

No outstanding items.
