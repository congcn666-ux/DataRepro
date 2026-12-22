"""D2-11. Run with CPython on Windows after cargo build --release --locked -p datarepro-cli."""
import argparse
import ctypes as ct
import hashlib
import json
from pathlib import Path
import sqlite3
import statistics
import subprocess
import tempfile
import time

TARGET = Path(__file__).resolve().parents[1] / "target"
CLI = TARGET / "release/datarepro.exe"


class Counters(ct.Structure):
    # PROCESS_MEMORY_COUNTERS, including all trailing SIZE_T fields.
    _fields_ = [("cb", ct.c_uint32), ("faults", ct.c_uint32),
                ("peak", ct.c_size_t), ("remaining", ct.c_size_t * 7)]


def measure(args):
    read = ct.WinDLL("psapi", use_last_error=True).GetProcessMemoryInfo
    read.argtypes = [ct.c_void_p, ct.POINTER(Counters), ct.c_uint32]
    counters = Counters()
    counters.cb = ct.sizeof(counters)
    start = time.perf_counter()
    with subprocess.Popen(args, stdout=subprocess.DEVNULL) as child:
        peak = 0
        while True:
            if read(int(child._handle), ct.byref(counters), counters.cb):
                peak = max(peak, counters.peak)
            if child.poll() is not None:
                break
            time.sleep(0.01)
        elapsed = time.perf_counter() - start
        if child.returncode != 1 or not peak:
            raise RuntimeError(f"unexpected exit {child.returncode} or missing peak {peak}")
        return round(elapsed, 4), peak


def inputs(root, rows):
    names = ["sku"] + [f"v{i}" for i in range(1, 12)]
    mapping = dict(zip(names, names))
    contract = dict(protocol=1, input_mapping=mapping, left_mapping=mapping,
                    right_mapping=mapping, business_keys=["sku"],
                    fields=[dict(canonical_name=n, field_type="text") for n in names])
    (root / "contract.json").write_text(json.dumps(contract), encoding="utf-8")
    for side in ("left", "right"):
        with (root / f"{side}.csv").open("w", encoding="utf-8", newline="") as out:
            out.write(",".join(names) + "\n")
            for i in range(1, rows + 1):
                values = [f"S{i:06d}"] + [str(i + j) for j in range(1, 12)]
                if side == "right" and i % 1000 == 0:
                    values[-1] = "changed"
                out.write(",".join(values) + "\n")


def trial(root, index, rows):
    project = root / f"trial-{index}"
    subprocess.run([CLI, "project", "init", "--dir", project, "--name", "benchmark"],
                   check=True, stdout=subprocess.DEVNULL)
    seconds, peak = measure([CLI, "compare", "--project", project,
                             "--left", root / "left.csv", "--right", root / "right.csv",
                             "--contract", root / "contract.json"])
    disk = sum(p.stat().st_size for p in project.rglob("*") if p.is_file())
    manifest, = project.glob("runs/*/compare_manifest.json")
    data = json.loads(manifest.read_bytes())
    if (data["status"], data["outcome"], data["total_diff_items"]) != (
            "completed", "unapproved_differences", rows // 1000):
        raise ValueError("unexpected manifest")
    db = sqlite3.connect((manifest.parent / "diffs.sqlite").as_uri() + "?mode=ro", uri=True)
    try:
        items = db.execute("SELECT key_display, field, left_value, right_value, kind, severity "
                           "FROM diff_items ORDER BY key_display").fetchall()
    finally:
        db.close()
    expected = [(f"S{i:06d}", "v11", str(i + 11), "changed") for i in range(1000, rows + 1, 1000)]
    if [item[:4] for item in items] != expected:
        raise ValueError(f"unexpected diff: {items[:2]}")
    digest = hashlib.sha256(json.dumps(items).encode()).hexdigest()
    return dict(index=index, seconds=seconds, peak_bytes=peak, disk_bytes=disk, diff_sha256=digest)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--smoke", action="store_true")
    smoke = parser.parse_args().smoke
    rows = 2000 if smoke else 100000
    root = Path(tempfile.mkdtemp(prefix="offline-", dir=TARGET))
    print(root, flush=True)
    inputs(root, rows)
    results = []
    for index in range(2 if smoke else 6):
        result = trial(root, index, rows)
        results.append(result)
        print(json.dumps(result), flush=True)
        (root / "results.json").write_text(json.dumps(results, indent=2), encoding="utf-8")
        if result["diff_sha256"] != results[0]["diff_sha256"]:
            raise ValueError("inconsistent differences")
    for metric in ("seconds", "peak_bytes", "disk_bytes"):
        samples = [r[metric] for r in results[1:]]
        print(metric, min(samples), statistics.median(samples), max(samples))


if __name__ == "__main__":
    main()
