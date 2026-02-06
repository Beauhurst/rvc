# RVC

RVC is an experimental, vibe-coded reimagining of [DVC](https://dvc.org). DVC is excellent — this project exists to explore what a data pipeline tool might look like if rebuilt from scratch with different trade-offs.

This is not production software. It's a playground for trying things out.

```sh
$ rvc status
download  ✓ up to date
prepare   ✓ up to date
analyze   ⚡ deps changed (analyze.py)

$ rvc run
▶ analyze
  ✓ completed in 1.2s

$ rvc metrics analyze
analyze:STATS
  rows: 891
  survived: 342
  survival_rate: 0.3838

analyze:AGE_HIST (histogram)
   bin      count   survival_rate
   0..10    62      0.612903
   10..20   102     0.401961
   20..30   220     0.350000
```

## Why RVC?

- **One YAML file** — no scattered `.dvc` files, everything in `rvc.yaml`
- **Named I/O as env vars** — inputs/outputs become `$TRAINING_DATA`, `$MODEL`, etc.
- **Smart caching** — content-addressed storage with reflinks when available
- **Rich metrics** — flat, timeseries, histograms; JSON/NDJSON/YAML/CSV; diffs across git refs
- **Parallel execution** — independent steps run concurrently
- **Fast** — written in Rust, minimal overhead

## Table of Contents

- [Install](#install)
- [Quick Start](#quick-start)
- [Commands](#commands)
- [Configuration](#configuration)
- [Metrics](#metrics)
- [Cache](#cache)
- [Example Project](#example-project)

## Install

```sh
git clone <repository-url>
cd rvc
cargo build --release
cp target/release/rvc /usr/local/bin/
```

Requires Rust 1.70+.

## Quick Start

Create `rvc.yaml`:

```yaml
steps:
  prepare:
    cmd: python prepare.py
    deps:
      - prepare.py
    inputs:
      RAW: data/raw.csv
    outputs:
      CLEAN: data/clean.csv

  train:
    cmd: python train.py
    deps:
      - train.py
    params:
      EPOCHS: '100'
    inputs:
      DATA: data/clean.csv
    outputs:
      MODEL: models/model.pkl
    metrics:
      STATS: metrics/train.json
```

Run it:

```sh
rvc status   # see what needs to run
rvc run      # execute the pipeline
rvc metrics  # view metrics
```

Your scripts access paths via environment variables:

```python
import os

data_path = os.environ["DATA"]      # "data/clean.csv"
model_path = os.environ["MODEL"]    # "models/model.pkl"
epochs = os.environ["EPOCHS"]       # "100"
```

## Commands

### `rvc status [STEP...]`

Shows pipeline state at a glance:

```sh
download  ✓ up to date
prepare   ⚡ inputs changed (RAW_DATA)
train     ● new step
export    ❄ frozen
```

| Symbol | Meaning                          |
| ------ | -------------------------------- |
| ✓      | Up to date                       |
| ●      | New step, never run              |
| ⚡     | Changed (inputs/deps/params/cmd) |
| ✗      | Missing files                    |
| ❄      | Frozen (skipped)                 |
| ↻      | Always runs                      |

### `rvc run [STEP...]`

Executes steps that need updating:

```sh
rvc run           # run full pipeline
rvc run train     # run specific step (and dependencies)
rvc run -f        # force re-run everything
rvc run -s        # sequential (disable parallelism)
rvc run -n        # dry run
rvc run -v        # verbose output
```

### `rvc metrics [SELECTOR...]`

View and compare metrics. Selectors filter output:

```sh
rvc metrics                        # all metrics
rvc metrics train                  # metrics from train step
rvc metrics train:STATS            # specific metric
rvc metrics train:STATS:accuracy   # specific field/column
```

Output formats:

```sh
rvc metrics --json       # structured JSON
rvc metrics --yaml       # structured YAML
rvc metrics --markdown   # markdown tables
```

Compare across git states:

```sh
rvc metrics --diff                      # auto-detect comparison
rvc metrics --diff --ref main           # compare to main branch
rvc metrics --diff --ref v1.0 --ref v2.0  # compare two tags
```

More on metrics [below](#metrics).

### `rvc dag`

Output pipeline graph in Mermaid format:

```sh
rvc dag                          # print to stdout
rvc dag --direction left-right   # horizontal layout
rvc dag -o pipeline.md           # write to file
```

### Global Options

```sh
rvc -d path/to/rvc.yaml ...   # alternate config file
rvc -v ...                     # verbose
rvc -n ...                     # dry run
```

## Configuration

### Anatomy of `rvc.yaml`

```yaml
settings:
  algorithm: blake2b # hash algorithm: md5, sha256, blake2b

vars:
  data_dir: data/v2

steps:
  train:
    cmd: python train.py
    wdir: src # working directory
    deps:
      - train.py # code dependencies (hashed)
    params:
      LEARNING_RATE: '0.001' # parameters (env vars)
    inputs:
      DATA: ${data_dir}/train.csv # input files (cached)
    outputs:
      MODEL: models/model.pkl # output files (cached)
      REPORT:
        path: reports/summary.txt
        persist: true # keep in git, don't cache
    metrics:
      STATS: metrics/stats.json # metric files (tracked)
    frozen: false # skip if true
    always_changed: false # always re-run if true
```

### What Gets Tracked

|                 | `deps`    | `params`  | `inputs`  | `outputs` | `metrics` |
| --------------- | --------- | --------- | --------- | --------- | --------- |
| Hashed          | ✓         | —         | ✓         | ✓         | ✓         |
| Cached          | —         | —         | ✓         | ✓         | —         |
| Env var         | —         | ✓         | ✓         | ✓         | ✓         |
| Triggers re-run | on change | on change | on change | on change | —         |

### Variables

Avoid repetition with `${var}` substitution:

```yaml
vars:
  base: data/experiment_42
  paths:
    train: ${base}/train.csv
    test: ${base}/test.csv

steps:
  prepare:
    inputs:
      TRAIN: ${paths.train}
      TEST: ${paths.test}
```

Variables expand in: `cmd`, `wdir`, `deps`, `inputs`, `outputs`, `metrics`, `params`.

## Metrics

RVC understands three metric shapes: **flat**, **timeseries**, and **histogram**.

Supported formats: [JSON](https://www.json.org/), [NDJSON](http://ndjson.org/) (newline-delimited JSON), [YAML](https://yaml.org/), and [CSV](https://en.wikipedia.org/wiki/Comma-separated_values).

### Flat Metrics

Key-value pairs. Supported formats:

```json
{ "accuracy": 0.95, "loss": 0.05, "epochs": 100 }
```

```yaml
accuracy: 0.95
loss: 0.05
```

```csv
metric,value
accuracy,0.95
loss,0.05
```

Output:

```sh
train:STATS
  accuracy: 0.95
  loss: 0.05
  epochs: 100
```

### Timeseries

Timestamped data points — perfect for training logs.

**[NDJSON](http://ndjson.org/)** (newline-delimited JSON) — one object per line, ideal for streaming:

```json
{"timestamp": "2026-02-06T10:00:00Z", "epoch": 1, "train_loss": 0.70, "val_acc": 0.68}
{"timestamp": "2026-02-06T10:00:01Z", "epoch": 2, "train_loss": 0.55, "val_acc": 0.75}
```

**JSON array:**

```json
[
  {
    "timestamp": "2026-02-06T10:00:00Z",
    "epoch": 1,
    "train_loss": 0.7,
    "val_acc": 0.68
  },
  {
    "timestamp": "2026-02-06T10:00:01Z",
    "epoch": 2,
    "train_loss": 0.55,
    "val_acc": 0.75
  }
]
```

**CSV:**

```csv
timestamp,epoch,train_loss,val_acc
2026-02-06T10:00:00Z,1,0.70,0.68
2026-02-06T10:00:01Z,2,0.55,0.75
```

Output (summarized by default, showing head/middle/tail):

```sh
train:TRAINING_LOG (timeseries)
points: 50
start: 2026-02-06T17:58:16Z
end: 2026-02-06T17:58:16Z
duration: +314.539ms
                         Δt   epoch   train_loss   val_acc
  ------------------------- ------- ------------ ---------
                       +0µs       1       0.6999    0.6816
                   +57.8ms      10       0.4801    0.8156
                        ...
                  +133.8ms      22       0.4502    0.8324
                        ...
                  +249.2ms      41       0.4601    0.8380
                  +314.5ms      50       0.4416    0.8436
```

Options:

```sh
rvc metrics --points 20    # show more points in summary
rvc metrics --all          # show all points
rvc metrics --timestamps   # show absolute timestamps instead of Δt
```

### Histograms

Binned data with `bin` or `bin_start`/`bin_end`:

```json
[
  { "bin_start": 0, "bin_end": 10, "count": 62, "survival_rate": 0.61 },
  { "bin_start": 10, "bin_end": 20, "count": 102, "survival_rate": 0.4 }
]
```

```csv
bin,count,survival_rate
0..10,62,0.61
10..20,102,0.40
```

Output:

```sh
analyze:AGE_HIST (histogram)
   bin      count   survival_rate
   0..10    62      0.612903
   10..20   102     0.401961
   20..30   220     0.350000
   30..40   167     0.437126
```

### Comparing Metrics

The `--diff` flag compares metrics across git states:

```sh
rvc metrics --diff                    # auto-detect (see below)
rvc metrics --diff --ref main         # working dir vs main
rvc metrics --diff --ref v1 --ref v2  # tag vs tag
```

**Auto-detection:**

- Uncommitted changes → compare working dir to HEAD
- On feature branch → compare to main/master
- On main, clean → compare HEAD to HEAD~1

**Flat diff:**

```sh
train:STATS
  accuracy: 0.92 → 0.95 +0.0300
  loss: 0.08 → 0.05 -0.0300
  epochs: 100
```

**Timeseries diff:**

```sh
train:TRAINING_LOG:val_acc
  start: 2026-02-06T17:58:16Z → 2026-02-06T18:54:23Z (+56.114m)
  end: 2026-02-06T17:58:16Z → 2026-02-06T18:54:23Z (+56.113m)
  duration: +314.539ms → +243.197ms (-71.342ms)
  points: 50 → 30 (-20)
          Δt base.val_acc curr.val_acc          Δ
  ---------- ------------ ------------ ----------
        +0µs     0.681600     0.776500    +0.0949
   +57.188ms     0.815600     0.826800    +0.0112
  +114.377ms     0.826800     0.838000    +0.0112
  +171.566ms     0.838000     0.832400    -0.0056
  +228.755ms     0.838000     0.838000    +0.0000
  +257.350ms     0.838000            ∅
  +285.944ms     0.832400            ∅
  +314.539ms     0.843600            ∅
```

When one series ends early, `∅` marks the missing values.

**Histogram diff:**

```sh
analyze:AGE_HIST
           bin   base.count   curr.count          Δ base.survival curr.survival          Δ
  ------------ ------------ ------------ ---------- -------------- -------------- ----------
         0..10           62           65         +3       0.612903       0.630000    +0.0171
        10..20          102           98         -4       0.401961       0.418367    +0.0164
        20..30          220          225         +5       0.350000       0.355556    +0.0056
```

Bins are matched by label. Missing bins show `∅`.

### Filtering

Drill down to specific metrics or fields:

```sh
# All metrics from analyze step
rvc metrics analyze

# Just the AGE_HIST metric
rvc metrics analyze:AGE_HIST

# Just the survival_rate column
rvc metrics analyze:AGE_HIST:survival_rate
```

Filter works with diff too:

```sh
rvc metrics analyze:AGE_HIST:survival_rate --diff
```

```sh
analyze:AGE_HIST:survival_rate
           bin base.survival curr.survival          Δ
  ------------ -------------- -------------- ----------
         0..10       0.612903       0.630000    +0.0171
        10..20       0.401961       0.418367    +0.0164
```

### Markdown Output

For reports and CI summaries:

```sh
rvc metrics --markdown
rvc metrics --diff --markdown
```

```markdown
### analyze:AGE_HIST

| bin    | base.count | curr.count | Δ   | base.survival | curr.survival | Δ       |
| ------ | ---------- | ---------- | --- | ------------- | ------------- | ------- |
| 0..10  | 62         | 65         | +3  | 0.612903      | 0.630000      | +0.0171 |
| 10..20 | 102        | 98         | -4  | 0.401961      | 0.418367      | +0.0164 |
```

## Cache

RVC stores outputs and inputs in `.rvc/cache/<prefix>/<hash>`. Files are deduplicated by content hash.

- **Reflinks** (macOS APFS, modern Linux) — instant, copy-on-write
- **Symlinks** — fallback on other filesystems

Clear cache: `rm -rf .rvc/cache`

Files with `persist: true` are tracked in git and not cached.

## Example Project

The `example/titanic/` directory contains a complete pipeline:

```sh
cd example/titanic
rvc run
```

```sh
▶ download
  ✓ completed in 0.8s
▶ analyze
  ✓ completed in 1.2s
```

View metrics:

```sh
rvc metrics
```

```sh
analyze:STATS
  rows: 891
  survived: 342
  survival_rate: 0.3838
  average_age: 29.70

analyze:AGE_SURVIVAL (histogram)
   bin      count   survival_rate
   0..10    62      0.612903
   10..20   102     0.401961
   20..30   220     0.350000
   30..40   167     0.437126
   40..50   89      0.382022
   50..60   48      0.416667
   60..70   19      0.315789
   70..80   6       0.000000
   80..90   1       1.000000
```

Compare after changes:

```sh
# edit analyze.py, then:
rvc metrics --diff
```

```sh
Comparing HEAD → (working)

analyze:STATS
  rows: 891
  survived: 342
  survival_rate: 0.3838
  average_age: 29.70 → 30.10 +0.4000
```

## Inspired By

[DVC](https://dvc.org) — a genuinely great tool. If you need something production-ready, use that.

## License

MIT
