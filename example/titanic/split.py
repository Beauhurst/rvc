#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["polars>=0.20.0"]
# ///
"""Split Titanic data into train/validation sets."""

import os

import polars as pl

INPUT = os.environ["TITANIC"]
TRAIN = os.environ["TRAIN"]
VAL = os.environ["VAL"]
VAL_RATIO = float(os.environ.get("VAL_RATIO", "0.2"))
SPLIT_SEED = int(os.environ.get("SPLIT_SEED", "42"))


def normalize_column(name: str) -> str:
    return name.strip().lower().replace(" ", "_").replace("/", "_")


def main() -> None:
    df = pl.read_csv(INPUT)
    df = df.rename({col: normalize_column(col) for col in df.columns})

    n = df.height
    val_n = int(n * VAL_RATIO)

    # Deterministic shuffle for reproducible splits
    shuffled = df.sample(fraction=1.0, shuffle=True, seed=SPLIT_SEED)

    val_df = shuffled.head(val_n)
    train_df = shuffled.tail(n - val_n)

    train_df.write_csv(TRAIN)
    val_df.write_csv(VAL)

    print(f"Split {n} rows -> train={train_df.height}, val={val_df.height}")


if __name__ == "__main__":
    main()
