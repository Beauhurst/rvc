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
