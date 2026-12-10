#!/usr/bin/env python3
"""List x86 memory operands that use a fixed displacement in a PE .text section."""

import argparse
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from capstone import CS_AC_WRITE, CS_ARCH_X86, CS_MODE_64, Cs
from capstone.x86 import X86_OP_MEM
from pe_triage import Pe


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pe", type=Path)
    parser.add_argument("disp", type=lambda value: int(value, 0))
    parser.add_argument("--rva", nargs=2, type=lambda value: int(value, 0), metavar=("LO", "HI"))
    args = parser.parse_args()

    pe = Pe(args.pe.read_bytes())
    text = next(section for section in pe.sections if section["name"] == ".text")
    needle = struct.pack("<i", args.disp)
    md = Cs(CS_ARCH_X86, CS_MODE_64)
    md.detail = True

    seen = set()
    start = text["raw_ptr"]
    end = start + text["raw_size"]
    at = pe.data.find(needle, start, end)
    while at >= 0:
        begin = max(start, at - 15)
        for insn in md.disasm(pe.data[begin : at + 8], 0x400000 + (begin - text["raw_ptr"] + text["vaddr"])):
            for op in insn.operands:
                if op.type != X86_OP_MEM or op.mem.disp != args.disp:
                    continue
                rva = insn.address - 0x400000
                if args.rva and not (args.rva[0] <= rva < args.rva[1]):
                    continue
                key = (rva, insn.mnemonic, insn.op_str)
                if key in seen:
                    continue
                seen.add(key)
                base = insn.reg_name(op.mem.base) if op.mem.base else "-"
                access = "W" if op.access & CS_AC_WRITE else "r"
                print(f"{rva:#08x} {access} {base:>4} {insn.mnemonic} {insn.op_str}")
        at = pe.data.find(needle, at + 1, end)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
