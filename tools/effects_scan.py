#!/usr/bin/env python3
"""List reference strings that match a pattern, with their RVA.

The engine stores Delphi form resources and string literals as length-prefixed
ASCII or UTF-16LE runs. `strings` is not available on every host, so this tool
scans the mapped image directly and prints the RVA of every match. An RVA can
be passed to `xref.py find-string` or `disasm_at.py`.

    python tools/effects_scan.py reference/reference-engine.dll reverb
    python tools/effects_scan.py reference/reference-engine.dll "fruity|delay" --utf16
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from pe_triage import Pe  # noqa: E402

MIN_RUN = 4


def runs(data: bytes, utf16: bool) -> list[tuple[int, str]]:
    found: list[tuple[int, str]] = []
    if utf16:
        units = [data[index : index + 2] for index in range(0, len(data) - 1, 2)]
        current: list[int] = []
        start = 0
        for index, unit in enumerate(units):
            low = unit[0]
            high = unit[1]
            printable = 0x20 <= low <= 0x7E and high == 0
            if printable:
                if not current:
                    start = index * 2
                current.append(low)
            else:
                if len(current) >= MIN_RUN:
                    found.append((start, bytes(current).decode("ascii")))
                current = []
        if len(current) >= MIN_RUN:
            found.append((start, bytes(current).decode("ascii")))
        return found

    current = []
    start = 0
    for index, byte in enumerate(data):
        if 0x20 <= byte <= 0x7E:
            if not current:
                start = index
            current.append(byte)
        else:
            if len(current) >= MIN_RUN:
                found.append((start, bytes(current).decode("ascii")))
            current = []
    if len(current) >= MIN_RUN:
        found.append((start, bytes(current).decode("ascii")))
    return found


def rva_of(pe: Pe, offset: int) -> int | None:
    for section in pe.sections:
        raw = section["raw_ptr"]
        size = section["raw_size"]
        if raw <= offset < raw + size:
            return offset - raw + section["vaddr"]
    return None


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("module", type=Path)
    parser.add_argument("pattern", help="case-insensitive regular expression")
    parser.add_argument("--utf16", action="store_true", help="scan UTF-16LE runs")
    parser.add_argument("--from-rva", type=lambda text: int(text, 0), default=0)
    parser.add_argument("--to-rva", type=lambda text: int(text, 0), default=1 << 32)
    parser.add_argument("--limit", type=int, default=200)
    args = parser.parse_args(argv)

    data = args.module.read_bytes()
    pe = Pe(data)
    regex = re.compile(args.pattern, re.IGNORECASE)
    shown = 0
    for offset, text in runs(data, args.utf16):
        if not regex.search(text):
            continue
        rva = rva_of(pe, offset)
        if rva is None or not (args.from_rva <= rva < args.to_rva):
            continue
        print(f"0x{rva:08x}  {text}")
        shown += 1
        if shown >= args.limit:
            break
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
