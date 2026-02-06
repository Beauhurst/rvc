import json
import os
import random
from datetime import UTC, datetime


def main():
    # Get input file path from environment variable
    prepared_file = os.environ["PREPARED"]

    # Get seed file path from environment variable
    seed_file = os.environ["SEED"]

    _min = int(os.environ["MIN_NUM"])
    _max = int(os.environ["MAX_NUM"])

    # Get output file path from environment variable
    output_file = os.environ["RANDOM_NUMBERS"]

    metrics_file = os.environ["RANDOM_STATS"]
    metrics_file_json = os.environ["RANDOM_STATS_JSON"]

    metrics = []

    # Read input from input file
    with open(prepared_file, "r") as f:
        input = f.read()

    with open(file=seed_file, mode="r") as f:
        seed = int(f.read())

    # Set random seed
    random.seed(seed)

    # Write output to file
    with open(output_file, "w") as f:
        for i, word in enumerate(input.split()):
            f.write(f"{word}: {random.randint(_min, _max)}\n")
            metrics.append({"timestamp": datetime.now(tz=UTC).isoformat(), "n": i})

    with open(metrics_file, "w") as f:
        for m in metrics:
            f.write(f"{m['timestamp']},{m['n']}\n")

    with open(metrics_file_json, "w") as f:
        json.dump(metrics, f, indent=2)


if __name__ == "__main__":
    main()
