#!/usr/bin/env python3
"""独立 Python 商品导入包装器。只接受 --request，提交后最后发布清单。"""
from __future__ import annotations

import csv
import hashlib
import json
import shutil
import sys
from pathlib import Path

BUILD_ID = "python-product-adapter@1"
FIELDS = [
    {"name": "sku", "field_type": "text", "nullable": False},
    {"name": "product_name", "field_type": "text", "nullable": False},
    {"name": "qty", "field_type": "integer", "nullable": False},
    {"name": "unit_price", "field_type": "decimal", "nullable": False},
    {"name": "amount", "field_type": "decimal", "nullable": False},
    {"name": "updated_at", "field_type": "date_time", "nullable": False},
]
HEADER = [f["name"] for f in FIELDS]


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(16384), b""):
            digest.update(chunk)
    return "sha256:" + digest.hexdigest()


def main() -> int:
    if len(sys.argv) != 3 or sys.argv[1] != "--request":
        print("用法: product_adapter.py --request <request.json>", file=sys.stderr)
        return 2
    req = json.loads(Path(sys.argv[2]).read_text(encoding="utf-8"))
    work = Path(req["work_dir"])
    output = Path(req["output_dir"])
    work.mkdir(parents=True, exist_ok=True)
    output.mkdir(parents=True, exist_ok=True)
    seed_copy = work / "seed_copy.dat"
    shutil.copyfile(req["seed_ref"], seed_copy)

    rows: list[dict] = []
    with Path(req["input_path"]).open("r", encoding="utf-8", newline="") as fh:
        reader = csv.DictReader(fh)
        if reader.fieldnames != HEADER:
            print("商品表头与样例契约不符", file=sys.stderr)
            return 1
        for index, raw in enumerate(reader, start=1):
            rows.append(
                {
                    "ordinal": index,
                    "fields": {
                        "sku": {"type": "text", "value": raw["sku"]},
                        "product_name": {"type": "text", "value": raw["product_name"]},
                        "qty": {"type": "integer", "value": int(raw["qty"])},
                        "unit_price": {"type": "decimal", "value": raw["unit_price"]},
                        "amount": {"type": "decimal", "value": raw["amount"]},
                        "updated_at": {"type": "date_time", "value": raw["updated_at"]},
                    },
                    "source_refs": [
                        {
                            "logical_row": index,
                            "physical_start_row": index + 1,
                            "physical_end_row": index + 1,
                            "origin_row": index,
                        }
                    ],
                }
            )

    records = output / "records.jsonl"
    with records.open("w", encoding="utf-8", newline="\n") as fh:
        for row in rows:
            fh.write(json.dumps(row, ensure_ascii=False, separators=(",", ":")))
            fh.write("\n")

    manifest = {
        "protocol": 1,
        "source_kind": "committed_import",
        "invocation_id": req["invocation_id"],
        "build_id": BUILD_ID,
        "status": "succeeded",
        "commit_status": "committed",
        "row_count": len(rows),
        "fields": FIELDS,
        "records_digest": sha256_file(records),
        "records_file": "records.jsonl",
    }
    tmp = output / "manifest.json.tmp"
    final = output / "manifest.json"
    tmp.write_text(json.dumps(manifest, ensure_ascii=False, indent=2), encoding="utf-8")
    tmp.replace(final)
    return 0


if __name__ == "__main__":
    sys.exit(main())
