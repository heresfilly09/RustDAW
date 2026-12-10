#!/usr/bin/env python3
"""Recover the Delphi object model from the module: class name, instance size,
ancestor, virtual slots and the published-method table.

    .venv/bin/python tools/rtti_map.py reference/reference-engine.dll
    .venv/bin/python tools/rtti_map.py reference/reference-engine.dll --class TMixVoice

A Delphi class reference R points at the first user virtual slot. The header and
the TObject virtual methods sit before R (System.pas, Win64 column):

    R-200  SelfPtr        -> R
    R-192  IntfTable
    R-184  AutoTable
    R-176  InitTable
    R-168  TypeInfo
    R-160  FieldTable
    R-152  MethodTable
    R-144  DynamicTable
    R-136  ClassName      -> ShortString
    R-128  InstanceSize   (u32)
    R-120  Parent         -> parent VMT base (points at the parent's SelfPtr)

The module is an image with preferred base 0x400000 and stores pointers as VAs,
so every stored pointer is converted back to an RVA by subtracting the base.
The self-pointer is the reliable anchor: scan for a qword at A equal to A + 200 + base
and reject every hit whose class name or instance size does not look sane.
"""

from __future__ import annotations

import argparse
import struct
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from pe_triage import Pe  # noqa: E402

VMT_SELF_PTR = -200
VMT_TYPE_INFO = -168
VMT_FIELD_TABLE = -160
VMT_METHOD_TABLE = -152
VMT_CLASS_NAME = -136
VMT_INSTANCE_SIZE = -128
VMT_PARENT = -120
VMT_HEADER = 200

MAX_INSTANCE_SIZE = 0x200000


class DelphiImage:
    def __init__(self, module: Path) -> None:
        self.data = module.read_bytes()
        self.pe = Pe(self.data)
        self.base = self.pe.image_base
        self.sections = self.pe.sections
        self.raw_hits = 0

    def offset(self, rva: int) -> int | None:
        return self.pe.offset_from_rva(rva)

    def q(self, rva: int) -> int | None:
        offset = self.offset(rva)
        if offset is None or offset + 8 > len(self.data):
            return None
        return struct.unpack_from("<Q", self.data, offset)[0]

    def u32(self, rva: int) -> int | None:
        offset = self.offset(rva)
        if offset is None or offset + 4 > len(self.data):
            return None
        return struct.unpack_from("<I", self.data, offset)[0]

    def rva(self, value: int | None) -> int | None:
        """Stored pointer (preferred-base VA) -> RVA."""
        if not value:
            return None
        if value >= self.base:
            return value - self.base
        return value  # tolerate plain RVAs

    def short_string(self, rva: int | None, limit: int = 255) -> str:
        if rva is None:
            return ""
        offset = self.offset(rva)
        if offset is None or offset + 1 > len(self.data):
            return ""
        length = self.data[offset]
        if length == 0 or length > limit:
            return ""
        text = self.data[offset + 1 : offset + 1 + length]
        if len(text) != length or not all(0x20 <= byte <= 0x7E for byte in text):
            return ""
        return text.decode("latin-1")

    def code_slots(self, class_ref: int, limit: int = 256) -> list[int]:
        """Virtual method slots start at the class reference and hold code VAs."""
        text = None
        for section in self.sections:
            if section["name"] == ".text":
                text = section
                break
        if text is None:
            return []
        slots: list[int] = []
        for index in range(limit):
            target = self.rva(self.q(class_ref + index * 8))
            if target is None or not (text["vaddr"] <= target < text["vaddr"] + text["vsize"]):
                break
            slots.append(target)
        return slots

    def class_name(self, class_ref: int) -> str:
        return self.short_string(self.rva(self.q(class_ref + VMT_CLASS_NAME)))

    def read_type_info(self, class_ref: int, name: str) -> dict | None:
        """TTypeInfo: kind, name, ClassType, ParentInfo, PropCount, UnitName."""
        rva = self.rva(self.q(class_ref + VMT_TYPE_INFO))
        offset = self.offset(rva) if rva is not None else None
        if offset is None:
            return None
        data = self.data
        kind = data[offset]
        length = data[offset + 1]
        type_name = data[offset + 2 : offset + 2 + length].decode("latin-1")
        cursor = offset + 2 + length
        if cursor + 18 > len(data):
            return None
        class_type, parent_info = struct.unpack_from("<QQ", data, cursor)
        cursor += 16
        prop_count = struct.unpack_from("<H", data, cursor)[0]
        cursor += 2
        if cursor + 1 > len(data):
            return None
        unit_length = data[cursor]
        if cursor + 1 + unit_length > len(data):
            return None
        unit = data[cursor + 1 : cursor + 1 + unit_length].decode("latin-1")
        if kind != 7 or type_name != name or class_type != class_ref + self.base:
            return None
        return {
            "unit": unit,
            "prop_count": prop_count,
            "parent_info": self.rva(parent_info),
        }

    def parent_base(self, class_ref: int) -> int | None:
        return self.rva(self.q(class_ref + VMT_PARENT))

    def parent_ref(self, class_ref: int) -> int | None:
        base = self.parent_base(class_ref)
        if base is None:
            return None
        # vmtParent points at the parent's SelfPtr; its value is the class ref.
        return self.rva(self.q(base))

    def scan_vmts(self) -> list[dict]:
        """Every qword A whose value is A + 200 is a SelfPtr slot (one per class)."""
        hits: list[int] = []
        for section in self.sections:
            if section["raw_size"] < 8:
                continue
            start = section["raw_ptr"]
            end = start + section["raw_size"] - 8
            vaddr = section["vaddr"]
            for offset in range(start, end + 1, 8):
                value = struct.unpack_from("<Q", self.data, offset)[0]
                if value == vaddr + (offset - start) + self.base + VMT_HEADER:
                    hits.append(vaddr + (offset - start) + VMT_HEADER)

        self.raw_hits = len(hits)
        bases = {hit - VMT_HEADER for hit in hits}
        found: dict[int, dict] = {}
        for class_ref in hits:
            if class_ref in found:
                continue
            name = self.class_name(class_ref)
            if not name:
                continue
            size = self.u32(class_ref + VMT_INSTANCE_SIZE)
            if size is None or size > MAX_INSTANCE_SIZE:
                continue
            type_info = self.read_type_info(class_ref, name)
            if type_info is None:
                continue
            parent = self.parent_base(class_ref)
            if parent is not None and parent not in bases:
                continue  # ancestor is not a VMT in this image
            found[class_ref] = {
                "name": name,
                "class_ref": class_ref,
                "instance_size": size,
                "parent_ref": self.parent_ref(class_ref),
                "type_info": self.rva(self.q(class_ref + VMT_TYPE_INFO)),
                "field_table": self.rva(self.q(class_ref + VMT_FIELD_TABLE)),
                "method_table": self.rva(self.q(class_ref + VMT_METHOD_TABLE)),
                "unit": type_info["unit"],
                "prop_count": type_info["prop_count"],
            }
        return sorted(found.values(), key=lambda item: item["class_ref"])


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Recover the Delphi class model.")
    parser.add_argument("module", type=Path)
    parser.add_argument("--class", dest="only", default=None, help="exact class name to dump")
    parser.add_argument("--unit", dest="unit", default=None, help="only classes from this unit")
    parser.add_argument("--slots", type=int, default=8, help="virtual slots to print")
    parser.add_argument("--limit", type=int, default=0, help="max classes in the table")
    args = parser.parse_args(argv)

    image = DelphiImage(args.module)
    classes = image.scan_vmts()
    by_ref = {item["class_ref"]: item for item in classes}

    print(f"self-pointer hits: {image.raw_hits}")
    print(f"classes passing name + TTypeInfo checks: {len(classes)}")
    print(f"rejected hits: {image.raw_hits - len(classes)}")
    if not classes:
        return 1
    print(f"with a parent in this image: {sum(1 for item in classes if item['parent_ref'] in by_ref)}")
    print(f"with virtual slots: {sum(1 for item in classes if image.code_slots(item['class_ref'], 1))}")
    print(f"distinct units: {len({item['unit'] for item in classes if item.get('unit')})}")
    print("")

    if args.only:
        matches = [item for item in classes if item["name"] == args.only]
        if not matches:
            print(f"no class named {args.only}")
            return 1
        for item in matches:
            parent = by_ref.get(item["parent_ref"])
            slots = image.code_slots(item["class_ref"], args.slots)
            print(f"class {item['name']}")
            print(f"  class ref       0x{item['class_ref']:x}")
            print(f"  instance size   {item['instance_size']}")
            print(f"  parent          {parent['name'] if parent else '-'}")
            print(f"  unit            {item.get('unit') or '-'}")
            print(f"  published props {item.get('prop_count', '-')}")
            print(f"  type info       0x{item['type_info']:x}" if item["type_info"] else "  type info       -")
            total = len(image.code_slots(item["class_ref"], 1024))
            print(f"  virtual slots   {total}")
            print(f"  slots           {', '.join('0x%x' % s for s in slots) or '<none>'}")
        return 0

    rows = classes
    if args.unit:
        rows = [item for item in rows if item.get("unit") == args.unit]
    if args.limit:
        rows = rows[: args.limit]
    print(f"{'class':<42} {'size':>8}  {'slots':>5}  {'parent':<30} unit")
    for item in rows:
        parent = by_ref.get(item["parent_ref"])
        slots = len(image.code_slots(item["class_ref"], 1024))
        print(
            f"{item['name']:<42} {item['instance_size']:>8}  {slots:>5}  "
            f"{(parent['name'] if parent else '-'):<30} {item.get('unit') or '-'}"
        )
    if args.unit and not rows:
        print(f"no classes from unit {args.unit}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
