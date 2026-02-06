#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["polars>=0.20.0"]
# ///
import json
import os

import polars as pl

INPUT = os.environ["TITANIC"]
REPORT = os.environ["REPORT"]
METRICS = os.environ["STATS"]
AGE_SERIES = os.environ["AGE_SURVIVAL"]
AGE_HIST_JSON = os.environ["AGE_HIST_JSON"]
AGE_BIN = int(os.environ.get("AGE_BIN", "10"))


def normalize_column(name: str) -> str:
    return name.strip().lower().replace(" ", "_").replace("/", "_")


def main() -> None:
    df = pl.read_csv(INPUT)
    df = df.rename({col: normalize_column(col) for col in df.columns})

    rows = df.height
    survived = df.filter(pl.col("survived") == 1).height
    survival_rate = survived / rows if rows else 0.0

    ages = df.select(pl.col("age").cast(pl.Float64, strict=False)).to_series()
    avg_age = ages.mean() if ages.len() else 0.0

    age_bins = (
        df.with_columns(pl.col("age").cast(pl.Float64, strict=False).alias("age_value"))
        .filter(pl.col("age_value").is_not_null())
        .with_columns(
            (pl.col("age_value") // AGE_BIN * AGE_BIN).cast(pl.Int64).alias("bin_start")
        )
        .with_columns((pl.col("bin_start") + AGE_BIN).alias("bin_end"))
        .group_by(["bin_start", "bin_end"])
        .agg(
            pl.len().alias("total"),
            (pl.col("survived") == 1).sum().alias("survived"),
        )
        .sort(["bin_start", "bin_end"])
        .with_columns((pl.col("survived") / pl.col("total")).alias("survival_rate"))
    )

    age_bins.select(
        pl.col("bin_start").cast(pl.Utf8).alias("bin"),
        pl.col("survival_rate"),
        pl.col("total").alias("count"),
    ).write_csv(AGE_SERIES)

    age_bins.select(
        pl.col("bin_start"),
        pl.col("bin_end"),
        pl.col("total").alias("count"),
        pl.col("survival_rate"),
    ).write_json(AGE_HIST_JSON)

    with open(REPORT, "w", encoding="utf-8") as f:
        f.write("Titanic summary\n")
        f.write(f"Rows: {rows}\n")
        f.write(f"Survived: {survived}\n")
        f.write(f"Survival rate: {survival_rate:.4f}\n")
        f.write(f"Average age: {avg_age:.2f}\n")

    metrics = {
        "rows": rows,
        "survived": survived,
        "survival_rate": round(survival_rate, 4),
        "average_age": round(avg_age, 2) if avg_age is not None else 0.0,
    }

    with open(METRICS, "w", encoding="utf-8") as f:
        json.dump(metrics, f, indent=2)
        f.write("\n")


if __name__ == "__main__":
    main()
