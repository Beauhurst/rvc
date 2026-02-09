#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["torch>=2.0.0", "polars>=0.20.0", "numpy>=1.24.0"]
# ///
"""Evaluate trained model on validation split."""

import json
import os

import polars as pl
import torch
import torch.nn as nn

VAL_INPUT = os.environ["VAL"]
MODEL_PATH = os.environ["MODEL"]
PREPROCESS_PATH = os.environ["PREPROCESS"]
EVAL_METRICS = os.environ["EVAL_METRICS"]


def normalize_column(name: str) -> str:
    return name.strip().lower().replace(" ", "_").replace("/", "_")


class SurvivalNet(nn.Module):
    def __init__(self, input_size: int, hidden_size: int):
        super().__init__()
        self.net = nn.Sequential(
            nn.Linear(input_size, hidden_size),
            nn.ReLU(),
            nn.Dropout(0.2),
            nn.Linear(hidden_size, hidden_size),
            nn.ReLU(),
            nn.Dropout(0.2),
            nn.Linear(hidden_size, 1),
            nn.Sigmoid(),
        )

    def forward(self, x):
        return self.net(x).squeeze(-1)


def load_val_features(preprocess: dict) -> tuple[torch.Tensor, torch.Tensor]:
    features = preprocess["features"]
    target = preprocess["target"]

    df = pl.read_csv(VAL_INPUT)
    df = df.rename({col: normalize_column(col) for col in df.columns})

    cols = [
        pl.col("pclass").cast(pl.Float32),
        pl.col("sex").replace({"male": 0, "female": 1}).cast(pl.Float32),
        pl.col("age").cast(pl.Float32),
        pl.col("sibsp").cast(pl.Float32),
        pl.col("parch").cast(pl.Float32),
        pl.col("fare").cast(pl.Float32),
        pl.col("survived").cast(pl.Float32),
    ]
    df = df.select(cols)

    for col in features:
        fill = preprocess["fills"][col]
        df = df.with_columns(pl.col(col).fill_null(fill).alias(col))

        min_val = preprocess["minmax"][col]["min"]
        max_val = preprocess["minmax"][col]["max"]
        if max_val > min_val:
            df = df.with_columns(
                ((pl.col(col) - min_val) / (max_val - min_val)).alias(col)
            )

    df = df.drop_nulls()

    x = torch.tensor(df.select(features).to_numpy(), dtype=torch.float32)
    y = torch.tensor(df.select(target).to_numpy().flatten(), dtype=torch.float32)
    return x, y


def main() -> None:
    with open(PREPROCESS_PATH, encoding="utf-8") as f:
        preprocess = json.load(f)

    hidden_size = int(preprocess.get("hidden_size", 32))
    model = SurvivalNet(input_size=len(preprocess["features"]), hidden_size=hidden_size)
    model.load_state_dict(torch.load(MODEL_PATH, map_location="cpu"))
    model.eval()

    x, y = load_val_features(preprocess)

    criterion = nn.BCELoss()
    with torch.no_grad():
        preds = model(x)
        loss = criterion(preds, y).item()
        pred_label = (preds > 0.5).float()
        acc = (pred_label == y).float().mean().item()

    tp = int(((pred_label == 1) & (y == 1)).sum().item())
    tn = int(((pred_label == 0) & (y == 0)).sum().item())
    fp = int(((pred_label == 1) & (y == 0)).sum().item())
    fn = int(((pred_label == 0) & (y == 1)).sum().item())

    metrics = {
        "val_rows": int(len(y)),
        "val_loss": round(loss, 4),
        "val_acc": round(acc, 4),
        "tp": tp,
        "tn": tn,
        "fp": fp,
        "fn": fn,
    }

    with open(EVAL_METRICS, "w", encoding="utf-8") as f:
        json.dump(metrics, f, indent=2)
        f.write("\n")

    print(f"Validation rows: {len(y)}")
    print(f"val_loss={loss:.4f} val_acc={acc:.4f}")


if __name__ == "__main__":
    main()
