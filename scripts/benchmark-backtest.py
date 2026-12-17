"""Measure the release CLI on deterministic minute candles with GNU time (Linux)."""

import argparse
from datetime import datetime, timedelta
import hashlib
import json
from pathlib import Path
from statistics import median
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import perf_counter_ns

ROOT = Path(__file__).resolve().parents[1]
HOLD = """TRELLIS_API_VERSION = 2
STRATEGY_ID = "benchmark-hold"
STRATEGY_VERSION = "1.0.0"

def on_close(context):
    return {"action": "hold", "reason": "Wait"}
"""


def positive(value):
    count = int(value)
    if count < 1:
        raise argparse.ArgumentTypeError("expected a positive count")
    return count


def prepare(directory, count):
    candles = directory / "candles.json"
    deposits = directory / "deposits.json"
    strategy = directory / "hold.py"
    strategy.write_text(HOLD, encoding="utf-8")
    deposits.write_text(json.dumps({
        "schema": "quant-trellis.deposits.v2", "asset": "USDT", "deposits": [],
    }), encoding="utf-8")
    # Write incrementally so larger inputs do not require a second in-memory market.
    with candles.open("w", encoding="utf-8") as output:
        output.write('{"schema":"quant-trellis.candles.v2","trading_pair":"BTC/USDT",'
                     '"interval":"1m","source":{"kind":"synthetic"},"candles":[')
        start = datetime(2025, 1, 1)
        for i in range(count):
            end = start + timedelta(minutes=1)
            if i:
                output.write(",")
            output.write(f'{{"open_time":"{start.isoformat()}Z","close_time":"{end.isoformat()}Z",'
                         '"open":"10000","high":"10000","low":"10000","close":"10000","volume":"1"}')
            start = end
        output.write("]}")
    return candles, deposits, strategy


def measure(command, repeat, rss_file):
    durations, peaks = [], []
    subprocess.run(command, check=True, stdout=subprocess.DEVNULL)  # warm up
    for _ in range(repeat):
        start = perf_counter_ns()
        subprocess.run(
            ["/usr/bin/time", "-f", "%M", "-o", rss_file, "--", *command],
            check=True, stdout=subprocess.DEVNULL,
        )
        durations.append(perf_counter_ns() - start)
        peaks.append(int(rss_file.read_text(encoding="ascii")))
    return median(durations) / 1_000_000, max(peaks)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/trellis")
    parser.add_argument("--candles", nargs="+", type=positive, default=[10_000])
    parser.add_argument("--repeat", type=positive, default=3)
    parser.add_argument("--mode", choices=["builtins", "python", "both"], default="both")
    parser.add_argument("--format", choices=["text", "json", "both"], default="both")
    args = parser.parse_args()
    binary = args.binary.resolve()
    if not binary.is_file():
        parser.error("build first with cargo build --locked --release -p trellis-cli")
    if not Path("/usr/bin/time").is_file():
        parser.error("GNU time is required at /usr/bin/time")
    with binary.open("rb") as executable:
        digest = hashlib.file_digest(executable, "sha256").hexdigest()
    print(f"binary_sha256={digest} python={sys.version.split()[0]} repeats={args.repeat}")
    print("candles mode format median_ms max_rss_KiB")
    with TemporaryDirectory() as temp:
        directory = Path(temp)
        for count in args.candles:
            candles, deposits, strategy = prepare(directory, count)
            for mode in ("builtins", "python"):
                if args.mode not in (mode, "both"):
                    continue
                for fmt in ("json", "text"):
                    if args.format not in (fmt, "both"):
                        continue
                    command = [binary, "backtest", "--candles", candles, "--deposits", deposits,
                               "--format", fmt]
                    if mode == "python":
                        command.extend(["--strategy", strategy, "--python", sys.executable])
                    elapsed, peak = measure(command, args.repeat, directory / "rss")
                    print(count, mode, fmt, f"{elapsed:.2f}", peak, flush=True)


if __name__ == "__main__":
    main()
