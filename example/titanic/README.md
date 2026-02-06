# Titanic Example

A complete RVC pipeline that downloads the Titanic dataset, analyzes survival patterns, and trains a neural network to predict survival.

## DAG

```mermaid
flowchart TD
    accTitle: Pipeline DAG
    download[download]
    analyze[analyze]
    split[split]
    train[train]
    evaluate[evaluate]
    download --> analyze
    download --> split
    split --> train
    split --> evaluate
    train --> evaluate
```

## Steps

1. **download** — fetches the Titanic CSV from csvbase
2. **analyze** — produces survival statistics and age-based histograms
3. **split** — creates deterministic train/validation CSV files
4. **train** — trains a PyTorch neural network on the training split, outputs training timeseries
5. **evaluate** — evaluates the trained model on the validation split

## Run

```sh
rvc run
```

## Metrics

View all metrics:

```sh
rvc metrics
```

View training progress (timeseries):

```sh
rvc metrics train:TRAINING_LOG
rvc metrics train:TRAINING_LOG --all          # show all epochs
rvc metrics train:TRAINING_LOG:train_acc      # just training accuracy
```

View validation evaluation metrics:

```sh
rvc metrics evaluate:EVAL_METRICS
```

View survival histograms:

```sh
rvc metrics analyze:AGE_SURVIVAL
rvc metrics analyze:AGE_HIST_JSON
```

## Compare

After making changes, compare metrics:

```sh
rvc metrics --diff
rvc metrics train:TRAINING_LOG --diff         # compare training curves
rvc metrics analyze:AGE_SURVIVAL --diff       # compare histograms
```

## Output Files

- `out/report.txt` — human-readable summary
- `out/metrics.json` — flat survival statistics (JSON)
- `out/age_survival.csv` — survival rate by age bin (CSV histogram)
- `out/age_hist.json` — histogram with bin boundaries (JSON)
- `data/train.csv` — training split
- `data/val.csv` — validation split
- `out/training_log.json` — epoch-by-epoch training metrics (NDJSON timeseries)
- `out/train_metrics.json` — final training summary (JSON)
- `out/eval_metrics.json` — validation evaluation metrics (JSON)
- `models/survival_net.pt` — trained PyTorch model
- `models/preprocess.json` — preprocessing config used by train/evaluate
