#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["torch>=2.0.0", "polars>=0.20.0", "numpy>=1.24.0"]
# ///
"""
Simple neural network to predict Titanic survival.
Outputs training metrics as a timeseries for RVC metrics demo.
"""

import json
import os
from datetime import datetime, timezone

import polars as pl
import torch
import torch.nn as nn
from torch.utils.data import DataLoader, TensorDataset

# Environment variables from RVC
INPUT = os.environ["TITANIC"]
MODEL_PATH = os.environ["MODEL"]
TRAINING_LOG = os.environ["TRAINING_LOG"]
FINAL_METRICS = os.environ["FINAL_METRICS"]

# Hyperparameters from RVC params
EPOCHS = int(os.environ.get("EPOCHS", "50"))
LEARNING_RATE = float(os.environ.get("LEARNING_RATE", "0.001"))
HIDDEN_SIZE = int(os.environ.get("HIDDEN_SIZE", "32"))
BATCH_SIZE = int(os.environ.get("BATCH_SIZE", "32"))


def normalize_column(name: str) -> str:
    return name.strip().lower().replace(" ", "_").replace("/", "_")


def load_and_preprocess():
    """Load titanic data and prepare features for training."""
    df = pl.read_csv(INPUT)
    df = df.rename({col: normalize_column(col) for col in df.columns})

    # Select features: pclass, sex, age, sibsp, parch, fare
    df = df.select(
        [
            pl.col("pclass").cast(pl.Float32),
            pl.col("sex").replace({"male": 0, "female": 1}).cast(pl.Float32),
            pl.col("age").cast(pl.Float32).fill_null(pl.col("age").mean()),
            pl.col("sibsp").cast(pl.Float32),
            pl.col("parch").cast(pl.Float32),
            pl.col("fare").cast(pl.Float32).fill_null(pl.col("fare").mean()),
            pl.col("survived").cast(pl.Float32),
        ]
    ).drop_nulls()

    # Normalize features (simple min-max)
    feature_cols = ["pclass", "sex", "age", "sibsp", "parch", "fare"]
    for col in feature_cols:
        min_val = df[col].min()
        max_val = df[col].max()
        if max_val > min_val:
            df = df.with_columns(
                ((pl.col(col) - min_val) / (max_val - min_val)).alias(col)
            )

    # Split features and target
    X = df.select(feature_cols).to_numpy()
    y = df.select("survived").to_numpy().flatten()

    return torch.tensor(X, dtype=torch.float32), torch.tensor(y, dtype=torch.float32)


class SurvivalNet(nn.Module):
    """Simple feedforward network for binary classification."""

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


def train():
    print(f"Loading data from {INPUT}")
    X, y = load_and_preprocess()
    print(f"Training on {len(X)} samples")

    # Train/val split (80/20)
    split_idx = int(len(X) * 0.8)
    X_train, X_val = X[:split_idx], X[split_idx:]
    y_train, y_val = y[:split_idx], y[split_idx:]

    train_loader = DataLoader(
        TensorDataset(X_train, y_train),
        batch_size=BATCH_SIZE,
        shuffle=True,
    )

    model = SurvivalNet(input_size=6, hidden_size=HIDDEN_SIZE)
    optimizer = torch.optim.Adam(model.parameters(), lr=LEARNING_RATE)
    criterion = nn.BCELoss()

    # Training loop with metrics collection
    training_log = []
    best_val_acc = 0.0

    print(f"Training for {EPOCHS} epochs...")
    for epoch in range(EPOCHS):
        model.train()
        epoch_loss = 0.0
        correct = 0
        total = 0

        for X_batch, y_batch in train_loader:
            optimizer.zero_grad()
            predictions = model(X_batch)
            loss = criterion(predictions, y_batch)
            loss.backward()
            optimizer.step()

            epoch_loss += loss.item() * len(X_batch)
            predicted = (predictions > 0.5).float()
            correct += (predicted == y_batch).sum().item()
            total += len(y_batch)

        train_loss = epoch_loss / total
        train_acc = correct / total

        # Validation
        model.eval()
        with torch.no_grad():
            val_pred = model(X_val)
            val_loss = criterion(val_pred, y_val).item()
            val_acc = ((val_pred > 0.5).float() == y_val).float().mean().item()

        if val_acc > best_val_acc:
            best_val_acc = val_acc
            torch.save(model.state_dict(), MODEL_PATH)

        # Log metrics with timestamp
        training_log.append(
            {
                "timestamp": datetime.now(timezone.utc).isoformat(),
                "epoch": epoch + 1,
                "train_loss": round(train_loss, 4),
                "train_acc": round(train_acc, 4),
                "val_loss": round(val_loss, 4),
                "val_acc": round(val_acc, 4),
            }
        )

        if (epoch + 1) % 10 == 0 or epoch == 0:
            print(
                f"  Epoch {epoch + 1:3d}: loss={train_loss:.4f} acc={train_acc:.4f} val_loss={val_loss:.4f} val_acc={val_acc:.4f}"
            )

    # Write training log as NDJSON (one JSON object per line)
    with open(TRAINING_LOG, "w") as f:
        for entry in training_log:
            f.write(json.dumps(entry) + "\n")

    # Write final metrics (flat)
    final = training_log[-1]
    final_metrics = {
        "epochs": EPOCHS,
        "final_train_loss": final["train_loss"],
        "final_train_acc": final["train_acc"],
        "final_val_loss": final["val_loss"],
        "final_val_acc": final["val_acc"],
        "best_val_acc": round(best_val_acc, 4),
    }
    with open(FINAL_METRICS, "w") as f:
        json.dump(final_metrics, f, indent=2)

    print(f"Training complete. Best validation accuracy: {best_val_acc:.4f}")
    print(f"Model saved to {MODEL_PATH}")


if __name__ == "__main__":
    train()
