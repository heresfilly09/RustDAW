#!/usr/bin/env python3
"""Disassemble a function (or a byte range) from a PE module with capstone.

    python tools/disasm_at.py <module.dll> --rva 0x1234 [--count 120] [--follow 2]

Output is one line per instruction, RVA addressed:

    0x000f729d0  55                  push rbp
    0x000f729d1  48 8b 05 12 34 00 00 mov rax, [rip+0x3412]   ; 0x00fa8be4 .data

Immediate call/jump targets, and RIP-relative memory operands, are resolved to an
RVA plus the section that holds them. If the target bytes look like a C string the
text is shown too, which is how most Delphi literals get attributed.

`--follow N` also disassembles the direct call targets, N levels deep, so one call
from an export can pull in the whole first layer of its callees. Needs capstone:

    python -m venv .venv && .venv/bin/pip install capstone
"""

from __future__ import annotations

import argparse
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from pe_triage import Pe  # noqa: E402

MAX_INSN_PER_FUNCTION = 2000


def _printable_runs(data: bytes, offset: int, limit: int = 48) -> str:
    chunk = data[offset : offset + limit]
    end = 0
    while end < len(chunk) and 0x20 <= chunk[end] <= 0x7E:
        end += 1
    if end < 4:
        return ""
    return chunk[:end].decode("latin-1")


class Disassembler:
    def __init__(self, pe: Pe) -> None:
        try:
            from capstone import CS_ARCH_X86, CS_MODE_64, Cs
            from capstone.x86 import X86_OP_IMM, X86_OP_MEM, X86_REG_RIP
        except ImportError as exc:  # pragma: no cover - environment issue
            raise SystemExit("error: capstone is not installed (pip install capstone)") from exc
        self.op_imm = X86_OP_IMM
        self.op_mem = X86_OP_MEM
        self.reg_rip = X86_REG_RIP
        self.pe = pe
        self.base = pe.image_base
        self.md = Cs(CS_ARCH_X86, CS_MODE_64)
        self.md.detail = True

    def resolve_thunk(self, rva: int, hops: int = 8) -> tuple[int, int]:
        """Follow 'jmp rel32' thunks (the .pdata jump table) to the real code.

        Returns (final_rva, hops_taken). Each chained tag rel32 is 5 bytes.
        """
        taken = 0
        while taken < hops:
            offset = self.pe.offset_from_rva(rva)
            if offset is None or self.pe.data[offset] != 0xE9:
                break
            rel = struct.unpack_from("<i", self.pe.data, offset + 1)[0]
            rva = rva + 5 + rel
            taken += 1
        return rva, taken

    def _target_note(self, rva: int) -> str:
        section = self.pe.section_at(rva)
        note = section["name"] if section else "?"
        offset = self.pe.offset_from_rva(rva)
        if offset is not None:
            text = _printable_runs(self.pe.data, offset)
            if text:
                note += f'  "{text}"'
        resolved, hops = self.resolve_thunk(rva)
        if hops:
            final = self.pe.section_at(resolved)
            note += f" -> thunk x{hops} to 0x{resolved:x} ({final['name'] if final else '?'})"
        return note

    def function(self, rva: int, label: str = "") -> tuple[list[str], list[int]]:
        start = self.pe.offset_from_rva(rva)
        lines: list[str] = []
        callees: list[int] = []
        if start is None:
            lines.append(f"; rva 0x{rva:x} is not in a section")
            return lines, callees
        history = self.md.disasm(self.pe.data[start : start + 8192], self.base + rva)
        lines.append(f"; function rva 0x{rva:x}" + (f"  ({label})" if label else ""))
        for instruction in history:
            insn_rva = instruction.address - self.base
            raw = instruction.bytes.hex(" ")
            text = f"{instruction.mnemonic} {instruction.op_str}".strip()
            note = ""
            if instruction.mnemonic in ("call", "jmp") and instruction.operands:
                operand = instruction.operands[0]
                if operand.type == self.op_mem and operand.mem.base == self.reg_rip:
                    target_rva = instruction.address + instruction.size + operand.mem.disp - self.base
                    note = self._target_note(target_rva)
                    if instruction.mnemonic == "call":
                        callees.append(target_rva)
                elif operand.type == self.op_imm:
                    target_rva = operand.imm - self.base
                    note = self._target_note(target_rva)
                    if instruction.mnemonic == "call" and 0 <= target_rva < self.pe.size_of_image:
                        callees.append(target_rva)
            elif instruction.operands:
                for operand in instruction.operands:
                    if operand.type == self.op_mem and operand.mem.base == self.reg_rip:
                        target_rva = instruction.address + instruction.size + operand.mem.disp - self.base
                        note = self._target_note(target_rva)
                        break
            line = f"  0x{insn_rva:08x}  {raw:<20} {text}"
            if note:
                line += f"   ; {note}"
            lines.append(line)
            if instruction.mnemonic == "ret" or instruction.mnemonic == "int3":
                break
            if len(lines) > MAX_INSN_PER_FUNCTION:
                lines.append("  ; ... truncated")
                break
        return lines, callees


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Disassemble functions from a PE module.")
    parser.add_argument("module", type=Path)
    parser.add_argument("--rva", type=lambda v: int(v, 0), action="append", required=True)
    parser.add_argument("--count", type=int, default=0, help="stop after N instructions per function")
    parser.add_argument("--follow", type=int, default=0, help="recursion depth for direct call targets")
    args = parser.parse_args(argv)

    if not args.module.is_file():
        print(f"error: no such file: {args.module}", file=sys.stderr)
        return 2
    pe = Pe(args.module.read_bytes())
    dis = Disassembler(pe)

    queue: list[tuple[int, int]] = [(rva, 0) for rva in args.rva]
    seen: set[int] = set()
    out: list[str] = []
    while queue:
        rva, depth = queue.pop(0)
        if rva in seen:
            continue
        seen.add(rva)
        section = pe.section_at(rva)
        if section is None or not (section["chars"] & 0x20000000):
            out.append(f"; rva 0x{rva:x} is not executable code, skipped")
            continue
        lines, callees = dis.function(rva)
        if args.count:
            body = lines[1 : 1 + args.count]
            lines = lines[:1] + body
        out.extend(lines)
        out.append("")
        if depth < args.follow:
            for callee in callees:
                queue.append((callee, depth + 1))
    print("\n".join(out))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
