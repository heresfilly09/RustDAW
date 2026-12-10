#!/usr/bin/env python3
"""Measure how calls resolve in the reference module, so the notes can quote numbers
that anyone can reproduce.

    python tools/probe_calls.py reference/reference-engine.dll
    python tools/probe_calls.py reference/reference-engine.dll --functions 1500 --cap 2048

Prints, for the first N functions of the exception directory:

  - call sites by destination section, after following the `.pdata` gate
  - how many hops each site needs (0 = direct, 1 = one gate)
  - gate sharing: distinct destinations against call sites
  - section flags, because the executable `.pdata` is the point of the exercise

Needs capstone: `.venv/bin/python tools/probe_calls.py ...`
"""

from __future__ import annotations

import argparse
import sys
from collections import Counter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from pe_triage import Pe, resolve_indirection  # noqa: E402


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Call resolution probe.")
    parser.add_argument("module", type=Path)
    parser.add_argument("--functions", type=int, default=1500)
    parser.add_argument("--cap", type=int, default=2048)
    args = parser.parse_args(argv)

    try:
        from capstone import CS_ARCH_X86, CS_MODE_64, Cs
        from capstone.x86 import X86_OP_IMM, X86_OP_MEM, X86_REG_RIP
    except ImportError:
        print("error: capstone is not installed (pip install capstone)", file=sys.stderr)
        return 2

    data = args.module.read_bytes()
    pe = Pe(data)
    md = Cs(CS_ARCH_X86, CS_MODE_64)
    md.detail = True

    print("sections (0x20000000 = executable, 0x40000000 = readable, 0x80000000 = writable):")
    for section in pe.sections:
        flags = section["chars"]
        print(
            f"  {section['name']:<9} 0x{flags:08x} "
            f"{'X' if flags & 0x20000000 else '-'}{'R' if flags & 0x40000000 else '-'}"
            f"{'W' if flags & 0x80000000 else '-'}  vsize={section['vsize']:<9} raw={section['raw_size']}"
        )

    table = pe.function_table()[: args.functions]
    by_section: Counter = Counter()
    hop_histogram: Counter = Counter()
    destinations: set[int] = set()
    sites = 0
    for begin, end in table:
        offset = pe.offset_from_rva(begin)
        if offset is None:
            continue
        code = data[offset : offset + min(end - begin, args.cap)]
        for instruction in md.disasm(code, pe.image_base + begin):
            if instruction.mnemonic != "call" or not instruction.operands:
                continue
            operand = instruction.operands[0]
            if operand.type == X86_OP_IMM:
                target = operand.imm - pe.image_base
            elif operand.type == X86_OP_MEM and operand.mem.base == X86_REG_RIP:
                target = instruction.address + instruction.size + operand.mem.disp - pe.image_base
            else:
                by_section["<indirect>"] += 1
                sites += 1
                continue
            sites += 1
            final, hops = resolve_indirection(pe, data, target)
            hop_histogram[hops] += 1
            destinations.add(final)
            section = pe.section_at(final)
            by_section[section["name"] if section else "outside image"] += 1

    print(f"\nprobe: first {len(table)} functions of the exception directory, {args.cap}-byte cap")
    print(f"call sites: {sites}")
    print("destination section after following gates:")
    for name, count in by_section.most_common():
        print(f"  {name:<14} {count}")
    print(f"distinct destinations: {len(destinations)}")
    print("hops needed to reach the destination:")
    for hops, count in sorted(hop_histogram.items()):
        print(f"  {hops} hop(s)   {count}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
