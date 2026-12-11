#!/usr/bin/env python3
"""Attribute code RVAs to Delphi VMT owners.

The RTTI reader gives every class reference and its virtual-slot pointers.
This tool inverts that relation: one code address can belong to several
classes when a subclass inherits a slot without overriding it. It also checks
each target against the exception-directory function starts, so a slot that
points into the middle of a body is visible.

    py -3 tools/attribute.py reference/reference-engine.dll
    py -3 tools/attribute.py reference/reference-engine.dll --rva 0x9285E0
    py -3 tools/attribute.py reference/reference-engine.dll --unit Mixer.Voices

The default output is a summary and the 40 most shared targets. Use
`--csv` for one row per (target, class, slot) and `--limit` for more rows.
"""

from __future__ import annotations

import argparse
import csv
import sys
from collections import Counter, defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from rtti_map import DelphiImage, VMT_HEADER  # noqa: E402


def function_starts(image: DelphiImage) -> set[int]:
    return {begin for begin, _ in image.pe.function_table()}


def collect(image: DelphiImage, classes: list[dict]) -> tuple[dict[int, list[tuple[str, int, str]]], int]:
    """target RVA -> [(class, slot, unit)], plus the slot count."""
    owners: dict[int, list[tuple[str, int, str]]] = defaultdict(list)
    total = 0
    for item in classes:
        slots = image.code_slots(item["class_ref"], 1024)
        total += len(slots)
        for slot, target in enumerate(slots):
            owners[target].append((item["name"], slot, item.get("unit") or ""))
    return owners, total


def print_target(image: DelphiImage, owners: dict[int, list[tuple[str, int, str]]], rva: int) -> int:
    starts = function_starts(image)
    print(f"target 0x{rva:x}")
    print(f"  function start  {'yes' if rva in starts else 'no'}")
    hits = owners.get(rva, [])
    if not hits:
        print("  no VMT slot points here")
        return 1
    print(f"  owners          {len(hits)}")
    for name, slot, unit in hits:
        print(f"    0x{rva:x}  slot {slot:<3}  {name}  [{unit}]")
    return 0


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Map code addresses to Delphi VMT owners.")
    parser.add_argument("module", type=Path)
    parser.add_argument("--rva", type=lambda value: int(value, 0), default=None)
    parser.add_argument("--unit", default=None)
    parser.add_argument("--csv", action="store_true")
    parser.add_argument("--limit", type=int, default=40)
    args = parser.parse_args(argv)

    image = DelphiImage(args.module)
    classes = image.scan_vmts()
    if args.unit:
        classes = [item for item in classes if item.get("unit") == args.unit]
        if not classes:
            print(f"no classes from unit {args.unit}")
            return 1
    owners, total_slots = collect(image, classes)
    if args.rva is not None:
        return print_target(image, owners, args.rva)

    starts = function_starts(image)
    targets = sorted(owners)
    in_text = [target for target in targets if any(
        section["name"] == ".text"
        and section["vaddr"] <= target < section["vaddr"] + section["vsize"]
        for section in image.sections
    )]
    exact = [target for target in in_text if target in starts]
    shared = {target: hits for target, hits in owners.items() if len(hits) > 1}
    unit_counts: Counter[str] = Counter()
    for hits in owners.values():
        for _, _, unit in hits:
            if unit:
                unit_counts[unit] += 1

    print(f"classes scanned        {len(classes)}")
    print(f"virtual slot pointers  {total_slots}")
    print(f"distinct targets       {len(targets)}")
    print(f"targets in .text       {len(in_text)}")
    print(f"exact function starts   {len(exact)} ({100.0 * len(exact) / max(1, len(in_text)):.1f}%)")
    print(f"shared targets         {len(shared)}")
    print(f"classes with a target  {sum(1 for item in classes if image.code_slots(item['class_ref'], 1))}")
    print("")
    print("top units by slot pointers")
    for unit, count in unit_counts.most_common(15):
        print(f"  {count:5}  {unit}")
    print("")
    print(f"most shared targets (top {args.limit})")
    ranked = sorted(shared.items(), key=lambda item: (-len(item[1]), item[0]))
    for target, hits in ranked[: args.limit]:
        names = ", ".join(sorted({name for name, _, _ in hits}))
        print(f"  0x{target:x}  {len(hits):4} owners  {names[:120]}")

    if args.csv:
        writer = csv.writer(sys.stdout)
        writer.writerow(["target", "function_start", "class", "slot", "unit"])
        for target in targets:
            for name, slot, unit in sorted(owners[target]):
                writer.writerow([f"0x{target:x}", int(target in starts), name, slot, unit])
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
