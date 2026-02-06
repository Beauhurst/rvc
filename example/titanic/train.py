#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["torch>=2.0.0", "polars>=0.20.0", "numpy>=1.24.0"]
# ///
"""Train a simple neural network for Titanic survival prediction."""

import json
import os
from datetime import datetime, timezone

import polars as pl
import torch
import torch.nn as nn
from torch.utils.data import DataLoader, TensorDataset

TRAIN_INPUT = os.environ["TRAIN"]
MODEL_PATH = os.environ["MODEL"]
PREPROCESS_PATH = os.environ["PREPROCESS"]
TRAINING_LOG = os.environ["TRAINING_LOG"]
FINAL_METRICS = os.environ["FINAL_METRICS"]

EPOCHS = int(os.environ.get("EPOCHS", "50"))
LEARNING_RATE = float(os.environ.get("LEARNING_RATE", "0.001"))
HIDDEN_SIZE = int(os.environ.get("HIDDEN_SIZE", "32"))
BATCH_SIZE = int(os.environ.get("BATCH_SIZE", "32"))

FEATURE_COLS = ["pclass", "sex", "age", "sibsp", "parch", "fare"]
TARGET_COL = "survived"


def normalize_column(name: str) -> str:
    return name.strip().lower().replace(" ", "_").replace("/", "_")


def prepare_training_frame() -> tuple[pl.DataFrame, dict]:
    df = pl.read_csv(TRAIN_INPUT)
    df = df.rename({col: normalize_column(col) for col in df.columns})

    df = df.select(
        [
            pl.col("pclass").cast(pl.Float32),
            pl.col("sex").replace({"male": 0, "female": 1}).cast(pl.Float32),
            pl.col("age").cast(pl.Float32),
            pl.col("sibsp").cast(pl.Float32),
            pl.col("parch").cast(pl.Float32),
            pl.col("fare").cast(pl.Float32),
            pl.col("survived").cast(pl.Float32),
        ]
    )

    preprocess = {
        "features": FEATURE_COLS,
        "target": TARGET_COL,
        "fills": {},
        "minmax": {},
        "hidden_size": HIDDEN_SIZE,
    }

    for col in FEATURE_COLS:
        fill = float(df[col].drop_nulls().mean() or 0.0)
        preprocess["fills"][col] = fill
        df = df.with_columns(pl.col(col).fill_null(fill).alias(col))

        min_val = float(df[col].min())
        max_val = float(df[col].max())
        preprocess["minmax"][col] = {"min": min_val, "max": max_val}

        if max_val > min_val:
            df = df.with_columns(((pl.col(col) - min_val) / (max_val - min_val)).alias(col))

    df = df.drop_nulls()
    return df, preprocess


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


def main() -> None:
    df, preprocess = prepare_training_frame()
    x = torch.tensor(df.select(FEATURE_COLS).to_numpy(), dtype=torch.float32)
    y = torch.tensor(df.select(TARGET_COL).to_numpy().flatten(), dtype=torch.float32)

    train_loader = DataLoader(TensorDataset(x, y), batch_size=BATCH_SIZE, shuffle=True)

    model = SurvivalNet(input_size=len(FEATURE_COLS), hidden_size=HIDDEN_SIZE)
    optimizer = torch.optim.Adam(model.parameters(), lr=LEARNING_RATE)
    criterion = nn.BCELoss()

    training_log = []
    best_train_acc = 0.0

    print(f"Training on {len(x)} rows for {EPOCHS} epochs")
    for epoch in range(EPOCHS):
        model.train()
        epoch_loss = 0.0
        correct = 0
        total = 0

        for xb, yb in train_loader:
            optimizer.zero_grad()
            preds = model(xb)
            loss = criterion(preds, yb)
            loss.backward()
            optimizer.step()

            epoch_loss += loss.item() * len(xb)
            pred_label = (preds > 0.5).float()
            correct += (pred_label == yb).sum().item()
            total += len(yb)

        train_loss = epoch_loss / total
        train_acc = correct / total

        if train_acc > best_train_acc:
            best_train_acc = train_acc
            torch.save(model.state_dict(), MODEL_PATH)

        training_log.append(
            {
                "timestamp": datetime.now(timezone.utc).isoformat(),
                "epoch": epoch + 1,
                "train_loss": round(train_loss, 4),
                "train_acc": round(train_acc, 4),
            }
        )

        if (epoch + 1) % 10 == 0 or epoch == 0:
            print(f"  epoch={epoch + 1:3d} loss={train_loss:.4f} acc={train_acc:.4f}")

    with open(TRAINING_LOG, "w", encoding="utf-8") as f:
        for entry in training_log:
            f.write(json.dumps(entry) + "\n")

    final = training_log[-1]
    with open(FINAL_METRICS, "w", encoding="utf-8") as f:
        json.dump(
            {
                "epochs": EPOCHS,
                "final_train_loss": final["train_loss"],
                "final_train_acc": final["train_acc"],
                "best_train_acc": round(best_train_acc, 4),
            },
            f,
            indent=2,
        )
        f.write("\n")

    with open(PREPROCESS_PATH, "w", encoding="utf-8") as f:
        json.dump(preprocess, f, indent=2)
        f.write("\n")

    print(f"Model saved to {MODEL_PATH}")
    print(f"Preprocess config saved to {PREPROCESS_PATH}")


if __name__ == "__main__":
    main()
