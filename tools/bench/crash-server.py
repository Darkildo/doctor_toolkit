#!/usr/bin/env python3
"""Measure a local release binary on Linux with synthetic events and a disposable DB."""
import argparse
import http.client
import json
import os
from pathlib import Path
import sqlite3
import statistics
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]


def clock_ticks(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().split()
    return int(fields[13]) + int(fields[14])


def rss(pid):
    return int(Path(f"/proc/{pid}/statm").read_text().split()[1]) * os.sysconf("SC_PAGE_SIZE")


def measure(process, db):
    address = process.stderr.readline().strip()
    if not address.startswith("listening on 127.0.0.1:"):
        raise RuntimeError(address)
    port = int(address.rsplit(":", 1)[1])
    empty_size = db.stat().st_size
    idle_start = clock_ticks(process.pid)
    time.sleep(5)
    consumed = clock_ticks(process.pid) - idle_start
    print(f"idle (5 s): RSS {rss(process.pid)} bytes, CPU {consumed} ticks"
          f" at {os.sysconf('SC_CLK_TCK')} Hz")

    event = json.loads((ROOT / "crates/doctor-crash-server/tests/event.json").read_text())
    durations = []
    for i in range(1000):
        event["event_id"] = f"{i + 1:032x}"
        payload = json.dumps(event, separators=(",", ":"))
        start = time.perf_counter_ns()
        client = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
        try:
            client.request("POST", "/v1/crashes", payload, {"Content-Type": "application/json"})
            response = client.getresponse()
            body = response.read()
        finally:
            client.close()
        durations.append((time.perf_counter_ns() - start) / 1e6)
        if response.status != 201 or json.loads(body)["event_id"] != event["event_id"]:
            raise RuntimeError(f"invalid receipt for request {i + 1}: HTTP {response.status}")

    with sqlite3.connect(db) as reader:
        counts = reader.execute("SELECT COUNT(*), COUNT(DISTINCT group_id) FROM events").fetchone()
        if counts != (1000, 1):
            raise RuntimeError(f"unexpected (event, group) counts: {counts}")
    print(f"1,000 loopback POSTs, {len(payload)} bytes per request body,"
          f" median {statistics.median(durations):.3f} ms,"
          f" p95 {sorted(durations)[949]:.3f} ms")
    print(f"SQLite growth {db.stat().st_size - empty_size} bytes, RSS {rss(process.pid)} bytes")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path,
                        default=ROOT / "target/release/doctor-crash-server")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        db = Path(tmp) / "bench.sqlite"
        with subprocess.Popen([args.binary, "--db", db, "serve", "--port", "0"],
                              stderr=subprocess.PIPE, text=True) as server:
            try:
                measure(server, db)
            finally:
                server.terminate()


if __name__ == "__main__":
    main()
