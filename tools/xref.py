#!/usr/bin/env python3
"""Call graph and data-reference index for a PE module.

Disassembles every function once, from the x64 exception directory, and keeps:

  - the call graph, with the `.pdata` call gates resolved to the real target
  - rip-relative data references, with the string at the target when there is one
  - function sizes, so a listing can be cut to the real body

The index is cached per module MD5 in `.cache/`, so queries are instant after the first
build. Build once, then ask questions:

    .venv/bin/python tools/xref.py reference/reference-engine.dll build
    .venv/bin/python tools/xref.py reference/reference-engine.dll find-string "DirectSound"
    .venv/bin/python tools/xref.py reference/reference-engine.dll callers 0xf729d0
    .venv/bin/python tools/xref.py reference/reference-engine.dll info 0xe64150

`find-string` is the entry point for every subsystem: the string is the clue, the function
that references it is the code, and `callers` walks up to the subsystem root.
"""

from __future__ import annotations

import argparse
import hashlib
import pickle
import re
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from pe_triage import Pe, resolve_indirection  # noqa: E402

CACHE_DIR = Path(".cache")
CACHE_FORMAT = 2
DATA_SECTIONS = {".data", ".rdata", ".rsrc", ".wd0", ".wd2", ".idata"}


def _string_at(data: bytes, offset: int, limit: int = 96) -> str:
    chunk = data[offset : offset + limit]
    end = 0
    while end < len(chunk) and 0x20 <= chunk[end] <= 0x7E:
        end += 1
    if end < 4:
        return ""
    return chunk[:end].decode("latin-1")


def _thunk_target(data: bytes, pe: Pe, rva: int, hops: int = 8) -> int:
    return resolve_indirection(pe, data, rva, hops)[0]


def cache_path(module: Path, digest: str) -> Path:
    return CACHE_DIR / f"xref-{digest[:16]}-{module.stem}.pkl"


def build(module: Path, limit: int | None = None) -> dict:
    from capstone import CS_ARCH_X86, CS_MODE_64, Cs
    from capstone.x86 import X86_OP_IMM, X86_OP_MEM, X86_REG_RIP

    data = module.read_bytes()
    pe = Pe(data)
    digest = hashlib.md5(data).hexdigest()
    path = cache_path(module, digest)
    if path.exists() and limit is None:
        with path.open("rb") as handle:
            cached = pickle.load(handle)
        if cached.get("format") == CACHE_FORMAT:
            return cached
        # An older index may use different keys: rebuild rather than answer wrongly.
        path.unlink()

    md = Cs(CS_ARCH_X86, CS_MODE_64)
    md.detail = True

    functions: dict[int, dict] = {}
    table = pe.function_table()
    if limit:
        table = table[:limit]
    for index, (begin, end) in enumerate(table):
        offset = pe.offset_from_rva(begin)
        if offset is None:
            continue
        code = data[offset : offset + min(end - begin, 262_144)]
        calls: list[int] = []
        refs: list[tuple[int, str]] = []
        for instruction in md.disasm(code, pe.image_base + begin):
            for operand in instruction.operands:
                if operand.type == X86_OP_MEM and operand.mem.base == X86_REG_RIP:
                    target = instruction.address + instruction.size + operand.mem.disp - pe.image_base
                    section = pe.section_at(target)
                    name = section["name"] if section else "?"
                    if name in DATA_SECTIONS:
                        note = ""
                        target_offset = pe.offset_from_rva(target)
                        if target_offset is not None:
                            note = _string_at(data, target_offset)
                            if not note and target >= 4:
                                # Delphi AnsiString: the length sits right before the text.
                                length_offset = target_offset - 4
                                if length_offset > 0:
                                    length = struct.unpack_from("<I", data, length_offset)[0]
                                    if 3 <= length <= 300:
                                        note = _string_at(data, target_offset, length)
                        refs.append((target, note))
                        break
            if instruction.mnemonic == "call" and instruction.operands:
                operand = instruction.operands[0]
                target = None
                if operand.type == X86_OP_IMM:
                    target = operand.imm - pe.image_base
                elif operand.type == X86_OP_MEM and operand.mem.base == X86_REG_RIP:
                    target = instruction.address + instruction.size + operand.mem.disp - pe.image_base
                if target is not None:
                    calls.append(_thunk_target(data, pe, target))
        functions[begin] = {"size": end - begin, "calls": calls, "refs": refs}
        if index % 5000 == 0:
            print(f"  {index}/{len(table)} functions", file=sys.stderr)

    index_data = {"format": CACHE_FORMAT, "digest": digest, "functions": functions, "image_base": pe.image_base}
    # A limited build is a benchmark, not an index: never let it replace the real cache.
    if limit is None:
        CACHE_DIR.mkdir(exist_ok=True)
        with path.open("wb") as handle:
            pickle.dump(index_data, handle)
    return index_data


def load(module: Path) -> dict:
    data = module.read_bytes()
    digest = hashlib.md5(data).hexdigest()
    path = cache_path(module, digest)
    if not path.exists():
        raise SystemExit(f"no index for this module; run: {sys.argv[0]} {module} build")
    with path.open("rb") as handle:
        return pickle.load(handle)


def callers_of(index: dict, rva: int) -> list[int]:
    return [caller for caller, entry in index["functions"].items() if rva in entry["calls"]]


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Call graph and data reference queries.")
    parser.add_argument("module", type=Path)
    parser.add_argument(
        "query", choices=["build", "find-string", "callers", "callees", "info", "import-callers"]
    )
    parser.add_argument("value", nargs="?", default="")
    parser.add_argument("--limit", type=int, default=None)
    parser.add_argument("--max-hits", type=int, default=25)
    args = parser.parse_args(argv)

    if not args.module.is_file():
        print(f"error: no such file: {args.module}", file=sys.stderr)
        return 2

    if args.query == "build":
        index = build(args.module, args.limit)
        print(f"functions indexed: {len(index['functions'])}")
        print(f"call edges:        {sum(len(f['calls']) for f in index['functions'].values())}")
        print(
            "data refs:         "
            f"{sum(len(f['refs']) for f in index['functions'].values())} (all into .data on this module)"
        )
        return 0

    index = load(args.module)
    functions = index["functions"]

    if args.query == "find-string":
        pattern = re.compile(args.value, re.IGNORECASE)
        hits = 0
        for rva in sorted(functions):
            for target, note in functions[rva]["refs"]:
                if note and pattern.search(note):
                    hits += 1
                    size = functions[rva]["size"]
                    print(f"  0x{rva:08x}  size={size:<6} ref 0x{target:08x}  \"{note[:80]}\"")
                    if hits >= args.max_hits:
                        print(f"  ... stopped at {args.max_hits}")
                        return 0
        if hits == 0:
            print("  <no match>")
        return 0

    if args.query == "import-callers":
        pe = Pe(args.module.read_bytes())
        slots = {rva: label for rva, label in pe.import_slots().items() if args.value.lower() in label.lower()}
        if not slots:
            print(f"  no import slot matches {args.value!r}")
            return 1
        total = 0
        for slot, label in sorted(slots.items(), key=lambda kv: kv[1]):
            found = callers_of(index, slot)
            total += len(found)
            print(f"  {label}  slot=0x{slot:x}  callers={len(found)}")
            for caller in found[: args.max_hits]:
                print(f"     0x{caller:08x}  size={functions.get(caller, {}).get('size', '?')}")
        if total == 0:
            print(
                "  note: zero is expected on this module. Code calls import gates in .idata, and\n"
                "  those slots hold scrambled pointers, so no call site matches a descriptor slot.\n"
                "  See docs/re-notes/00-triage.md section 9."
            )
        return 0

    rva = int(args.value, 0)

    if args.query == "callers":
        found = callers_of(index, rva)
        print(f"callers of 0x{rva:x}: {len(found)}")
        for caller in found[: args.max_hits]:
            print(f"  0x{caller:08x}  size={functions.get(caller, {}).get('size', '?')}")
        return 0

    if args.query == "callees":
        entry = functions.get(rva)
        if not entry:
            print(f"  no function at 0x{rva:x}")
            return 1
        print(f"callees of 0x{rva:x}: {len(entry['calls'])}")
        for target in sorted(set(entry["calls"]))[: args.max_hits]:
            print(f"  0x{target:08x}")
        return 0

    # info
    entry = functions.get(rva)
    if not entry:
        print(f"  no function at 0x{rva:x}")
        return 1
    print(f"function 0x{rva:x}")
    print(f"  size      {entry['size']}")
    print(f"  callers   {len(callers_of(index, rva))}")
    print(f"  callees   {len(set(entry['calls']))}")
    pe = Pe(args.module.read_bytes())
    slots = pe.import_slots()
    imports_called = sorted({slots[t] for t in entry["calls"] if t in slots})  # noqa: RUF005
    if imports_called:
        print("  imports   " + ", ".join(imports_called[:12]))
    strings = [note for _target, note in entry["refs"] if note]
    print(f"  strings   {len(strings)}")
    for note in strings[:12]:
        print(f"    \"{note[:90]}\"")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
