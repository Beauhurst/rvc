# AGENTS.md

## Overview

This repo contains the RVC CLI for managing data pipeline steps, their dependencies, and cached outputs. The tool is written in Rust and uses YAML configuration (`rvc.yaml`) plus a lockfile (`rvc.lock`) to track state.

## Style Guidelines

- Keep code simple, explicit, and legible.
- Prefer straightforward, terse wording in documentation and comments.
- Documentation should explain intent and behaviour, not just restate code.
- Favour readability over clever abstractions.

## Testing Guidelines

- Default to end-to-end tests that validate behaviour through the CLI.
- Avoid unit tests that mirror internal implementation details unless necessary.
- When adding tests, prioritize coverage of real-world workflows.

## Workflow

- When in agent mode, always compile the final result so that we can use it right away

## Architecture

High-level module boundaries:

- `src/main.rs`: minimal entrypoint (CLI parse + dispatch into app layer).
- `src/app/`: CLI orchestration by command:
  - `mod.rs`: top-level dispatch
  - `status.rs`: status command flow
  - `pipeline.rs`: run command flow
  - `dag.rs`: DAG command flow
  - `metrics.rs`: metrics command flow
- `src/config.rs`: YAML parsing, variable interpolation, validated runtime config.
- `src/dag.rs`: dependency graph computation and DAG rendering inputs.
- `src/executor.rs`: step execution, caching hooks, status rendering.
- `src/metrics.rs` + `src/metrics/`:
  - `types.rs`: metric domain types/format detection
  - `parse.rs`: JSON/NDJSON/YAML/CSV parsing
  - `format.rs`: rendering/serialization helpers
  - `diff.rs`: diffing/resampling/delta computation
- `src/git.rs`: git/ref utilities for diff baselines.
- `src/lock.rs`: lockfile model and persistence.
- `src/hash.rs`: hashing and file/directory fingerprinting.
- `src/gitignore.rs`: managed `.gitignore` section updates.

Design principles:

- Keep command orchestration in `app/`; keep domain logic in dedicated modules.
- Prefer deterministic behavior for graph traversal and rendering.
- Default to end-to-end tests for behavior and regressions.
- Keep functions explicit and single-purpose over clever abstraction.
