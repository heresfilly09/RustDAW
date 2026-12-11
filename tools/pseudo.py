#!/usr/bin/env python3
"""Print a control-flow sketch of a function from a PE module.

This is not source recovery. It uses the x64 exception directory for the exact
function bounds, capstone for the instruction stream, and prints basic blocks,
labels, branches, calls and returns. It exists because Borer does not discover
every function start: `0x928810` is in the exception table but not in Borer's
function list. This tool reads the table directly.

    py -3 tools/pseudo.py reference/reference-engine.dll --rva 0x928810
    py -3 tools/pseudo.py reference/reference-engine.dll --rva 0xE52EA0 --owners

`--owners` also asks the VMT attribution reader which class, slot and unit owns
the entry point. That costs one full scan and is off by default.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from pe_triage import Pe, resolve_indirection  # noqa: E402

MAX_INSNS = 4_000
CONDITIONAL = {
    "je",
    "jne",
    "jz",
    "jnz",
    "ja",
    "jae",
    "jb",
    "jbe",
    "jg",
    "jge",
    "jl",
    "jle",
    "js",
    "jns",
    "jo",
    "jno",
    "jp",
    "jnp",
    "jcxz",
    "jecxz",
    "jrcxz",
}
TERMINATORS = {"ret", "retn", "int3", "ud2", "hlt"}


def find_bounds(pe: Pe, rva: int) -> tuple[int, int]:
    for begin, end in pe.function_table():
        if begin <= rva < end:
            return begin, end
    return rva, min(rva + 0x400, pe.size_of_image)


def resolve_call(pe: Pe, target: int) -> str:
    target_rva = target - pe.image_base
    section = pe.section_at(target_rva)
    name = section["name"] if section else "?"
    resolved, hops = resolve_indirection(pe, pe.data, target_rva)
    if hops:
        final = pe.section_at(resolved)
        where = final["name"] if final else "?"
        if where == ".idata":
            return f"sub_{target_rva:x} -> .idata 0x{resolved:x} (import name hidden)"
        return f"sub_{target_rva:x} -> 0x{resolved:x} ({where})"
    return f"sub_{target_rva:x} ({name})"


def operands(instruction) -> str:
    text = instruction.op_str
    return text


def sketch(pe: Pe, rva: int) -> list[str]:
    from capstone import CS_ARCH_X86, CS_MODE_64, Cs
    from capstone.x86 import X86_OP_IMM

    begin, end = find_bounds(pe, rva)
    offset = pe.offset_from_rva(begin)
    if offset is None:
        return [f"; rva 0x{begin:x} is not in a section"]
    code = pe.data[offset : offset + min(end - begin, 262_144)]
    md = Cs(CS_ARCH_X86, CS_MODE_64)
    md.detail = True
    instructions = []
    for instruction in md.disasm(code, pe.image_base + begin):
        instructions.append(instruction)
        if len(instructions) >= MAX_INSNS:
            break

    labels: set[int] = {begin}
    for instruction in instructions:
        if instruction.mnemonic in CONDITIONAL or instruction.mnemonic in ("jmp", "call"):
            if instruction.operands and instruction.operands[0].type == X86_OP_IMM:
                target = instruction.operands[0].imm - pe.image_base
                if begin <= target < end:
                    labels.add(target)

    lines = [f"; function 0x{begin:x}", f"; size {end - begin} bytes", f"func_{begin:x}:"]
    index = 0
    while index < len(instructions):
        instruction = instructions[index]
        address = instruction.address - pe.image_base
        if address in labels:
            lines.append(f"L_{address:x}:")
        mnemonic = instruction.mnemonic
        text = operands(instruction)
        if mnemonic == "call":
            if instruction.operands and instruction.operands[0].type == X86_OP_IMM:
                target = instruction.operands[0].imm
                if pe.image_base <= target < pe.image_base + pe.size_of_image:
                    lines.append(f"  call {resolve_call(pe, target)}")
                else:
                    lines.append(f"  call 0x{target:x} (outside image)")
            else:
                lines.append(f"  call {text} (indirect)")
        elif mnemonic == "jmp":
            if instruction.operands and instruction.operands[0].type == X86_OP_IMM:
                target = instruction.operands[0].imm - pe.image_base
                if begin <= target < end:
                    lines.append(f"  goto L_{target:x}")
                else:
                    lines.append(f"  goto 0x{target:x} (outside function)")
            else:
                lines.append(f"  goto {text} (indirect)")
        elif mnemonic in CONDITIONAL:
            if instruction.operands and instruction.operands[0].type == X86_OP_IMM:
                target = instruction.operands[0].imm - pe.image_base
                if begin <= target < end:
                    lines.append(f"  if {mnemonic} goto L_{target:x}")
                else:
                    lines.append(f"  if {mnemonic} goto 0x{target:x}")
            else:
                lines.append(f"  if {mnemonic} goto {text}")
        elif mnemonic in TERMINATORS:
            lines.append("  return")
        else:
            lines.append(f"  {mnemonic} {text}".rstrip())
        index += 1
    if len(instructions) >= MAX_INSNS:
        lines.append("  ; truncated at the instruction cap")
    lines.append("")
    return lines


def owner_lines(rva: int) -> list[str]:
    from rtti_map import DelphiImage

    module = Path(sys.argv[1])
    image = DelphiImage(module)
    owners: list[str] = []
    for item in image.scan_vmts():
        for slot, target in enumerate(image.code_slots(item["class_ref"], 1024)):
            if target == rva:
                owners.append(f"; owner {item['name']} slot {slot} [{item.get('unit') or '-'}]")
    return owners


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Control-flow sketch of one function.")
    parser.add_argument("module", type=Path)
    parser.add_argument("--rva", type=lambda value: int(value, 0), required=True)
    parser.add_argument("--owners", action="store_true", help="also print the VMT owner")
    args = parser.parse_args(argv)

    if not args.module.is_file():
        print(f"error: no such file: {args.module}", file=sys.stderr)
        return 2
    pe = Pe(args.module.read_bytes())
    begin, _ = find_bounds(pe, args.rva)
    if begin != args.rva:
        print(f"; 0x{args.rva:x} is inside function 0x{begin:x}; starting at the entry")
    lines = sketch(pe, args.rva)
    if args.owners:
        lines = lines[:1] + owner_lines(args.rva) + lines[1:]
    print("\n".join(lines))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
