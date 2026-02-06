# RVC

RVC is an experimental, vibe-coded reimagining of [DVC](https://dvc.org). DVC is excellent — this project exists to explore what a data pipeline tool might look like if rebuilt from scratch to suit my own preferences and ideas about the experience.

This is not production software. It's a playground for trying things out.

## What's different from DVC?

A few things I wanted to explore:

- **Explicit separation of inputs and dependencies.** Inputs are data files — named, cached, and exposed as environment variables. Dependencies are code and config files — hashed for change detection, but not cached or named. DVC treats both the same; I think the distinction matters.
- **Everything is one YAML file.** No `.dvc` files scattered around. One `rvc.yaml` defines the whole pipeline, parameters and settings.
- **Named inputs/outputs as environment variables.** Instead of positional references, inputs and outputs get names that become env vars automatically. Your scripts just read `$INPUT_FILE` or `os.environ['MODEL']`.
- **Built in Rust.** Mostly because I wanted to try it.

## Install

```sh
git clone <repository-url>
cd rvc
cargo build --release
cp target/release/rvc /usr/local/bin/  # optional
```

Requires Rust 1.70+.

## Quick start

Create an `rvc.yaml`:

```yaml
steps:
  process:
    cmd: python process.py
    inputs:
      RAW_DATA: data/raw.csv
    deps:
      - process.py
    outputs:
      PROCESSED: data/processed.csv
```

```sh
rvc status   # see what needs to run
rvc run      # run it
rvc status   # should be up to date
```

## Commands

### `rvc status [STEP...]`

Shows which steps need to run and why.

```sh
prepare   ✓ up to date
train     ⚡ inputs changed (DATA)
evaluate  ● new step
export    ❄ frozen
```

### `rvc run [STEP...]`

Runs steps that need updating. Independent steps run in parallel.

```sh
rvc run              # run the pipeline
rvc run -n           # dry run
rvc run -v           # verbose (shows commands, env vars, working dirs)
rvc run -f           # force re-run everything
rvc run -s           # sequential (no parallelism)
```

### `rvc dag`

Outputs the pipeline graph in Mermaid format.

```sh
rvc dag                          # print to stdout
rvc dag --direction left-right   # change layout
rvc dag -o pipeline.md           # write to file
```

Works in GitHub/GitLab Markdown, VS Code with a Mermaid extension, or [mermaid.live](https://mermaid.live).

### Global options

```sh
rvc -d path/to/rvc.yaml ...   # use a different config file
rvc -n ...                     # dry run
rvc -v ...                     # verbose
```

## Writing `rvc.yaml`

### Inputs, dependencies, and outputs

|                        | `inputs`           | `deps`                 | `outputs`                               |
| ---------------------- | ------------------ | ---------------------- | --------------------------------------- |
| What                   | Data files         | Code, configs, scripts | Produced files                          |
| YAML format            | `NAME: path` (map) | `- path` (list)        | `NAME: path` or `NAME: {path, persist}` |
| Hashed                 | ✓                  | ✓                      | ✓                                       |
| Cached in `.rvc/cache` | ✓ (source only)    | ✗                      | ✓ (unless `persist: true`)              |
| Exposed as env var     | ✓ (by name)        | ✗                      | ✓ (by name)                             |
| Git-ignored            | ✗                  | ✗                      | ✓ (unless `persist: true`)              |

```yaml
steps:
  train:
    cmd: python train.py
    inputs:
      TRAINING_DATA: data/train.csv # data file — cached, $TRAINING_DATA env var
      CONFIG: config/params.yaml # config as data — cached, $CONFIG env var
    deps:
      - train.py # script — hashed but not cached
    outputs:
      MODEL: models/model.pkl # output — cached, $MODEL env var
    params:
      EPOCHS: '100' # tracked value, $EPOCHS env var
```

Outputs can also use a long form when you need extra flags:

```yaml
outputs:
  REPORT:
    path: out/report.txt
    persist: true # track in git (excluded from RVC-managed .gitignore)
```

When this step runs, environment variables are set for inputs, outputs, and params:

```python
import os
data = os.environ['TRAINING_DATA']   # "data/train.csv"
model = os.environ['MODEL']          # "models/model.pkl"
epochs = os.environ['EPOCHS']        # "100"
```

### Settings

```yaml
settings:
  algorithm: sha256 # md5 (default), sha256, or blake2b
```

### Variables

Avoid repetition with `${VAR}` substitution. Supports nesting.

```yaml
vars:
  data_dir: data/v2
  paths:
    raw: ${data_dir}/raw.csv
    processed: ${data_dir}/processed.csv

steps:
  process:
    cmd: python process.py
    inputs:
      RAW: ${paths.raw}
    outputs:
      PROCESSED: ${paths.processed}
```

Variables are substituted in `cmd`, `wdir`, input paths, dep paths, output paths, and param values.

### Step options

| Property         | Required | Description                                   |
| ---------------- | -------- | --------------------------------------------- |
| `cmd`            | Yes      | Shell command to run                          |
| `inputs`         | No       | Named data files (env vars, hashed, cached)   |
| `deps`           | No       | Dependency file paths (hashed only)           |
| `outputs`        | No       | Named output files (env vars, hashed, cached) |
| `params`         | No       | Named parameters (env vars, tracked by value) |
| `wdir`           | No       | Working directory                             |
| `frozen`         | No       | Skip this step                                |
| `always_changed` | No       | Always re-run this step                       |

### Working directory

```yaml
steps:
  build:
    cmd: npm run build
    wdir: frontend
```

### Frozen and always-run steps

```yaml
steps:
  expensive:
    cmd: python heavy.py
    frozen: true # skipped during rvc run

  fetch:
    cmd: curl -o $OUTPUT https://api.example.com/data
    always_changed: true # always runs
    outputs:
      OUTPUT: data/latest.json
```

## Status indicators

| Symbol | Status           | Meaning                               |
| ------ | ---------------- | ------------------------------------- |
| ✓      | up to date       | Nothing to do                         |
| ●      | new step         | Never been run                        |
| ⚡     | inputs changed   | Input data files changed              |
| ⚡     | deps changed     | Dependency files changed              |
| ⚡     | params changed   | Parameter values changed              |
| ⚡     | upstream changed | An upstream step needs to run         |
| ⚡     | cmd changed      | Command was modified                  |
| ⚡     | outputs changed  | Outputs modified externally           |
| ✗      | inputs missing   | Required input files don't exist      |
| ✗      | deps missing     | Required dependency files don't exist |
| ✗      | outputs missing  | Expected outputs don't exist          |
| ❄      | frozen           | Step is frozen                        |
| ↻      | always run       | Step always executes                  |

## Cache

Outputs and source input files are stored in `.rvc/cache/<prefix>/<hash>`. The original file path becomes a reflink (macOS APFS, Linux with support) or symlink to the cached copy. Dependencies (scripts, configs listed under `deps`) are not cached — only hashed for change detection. Outputs marked with `persist: true` are not cached or replaced.

To clear the cache: `rm -rf .rvc/cache`.

## Example

```yaml
settings:
  algorithm: blake2b

vars:
  data_dir: data

steps:
  prepare:
    cmd: cat $RAW | tr 'a-z' 'A-Z' > $PREPARED
    inputs:
      RAW: ${data_dir}/raw.txt
    outputs:
      PREPARED: ${data_dir}/prepared.txt

  count:
    cmd: wc -w < $INPUT > $COUNT
    inputs:
      INPUT: ${data_dir}/prepared.txt
    outputs:
      COUNT: ${data_dir}/word_count.txt

  analyze:
    cmd: python3 analyze.py
    deps:
      - analyze.py
    inputs:
      DATA: ${data_dir}/prepared.txt
      WORD_COUNT: ${data_dir}/word_count.txt
    outputs:
      REPORT: out/report.txt
    params:
      THRESHOLD: '0.5'
```

## Inspired by

[DVC](https://dvc.org) — a genuinely great tool. If you need something production-ready, use that.

## License

MIT
