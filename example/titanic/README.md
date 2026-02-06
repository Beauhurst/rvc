# Titanic Example

A complete RVC pipeline that downloads the Titanic dataset, analyzes survival patterns, and trains a neural network to predict survival.

## Steps

1. **download** — fetches the Titanic CSV from csvbase
2. **analyze** — produces survival statistics and age-based histograms
3. **train** — trains a PyTorch neural network, outputs training timeseries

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
rvc metrics train:TRAINING_LOG:val_acc        # just validation accuracy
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
- `out/training_log.json` — epoch-by-epoch training metrics (NDJSON timeseries)
- `out/train_metrics.json` — final training results (JSON)
- `models/survival_net.pt` — trained PyTorch model
