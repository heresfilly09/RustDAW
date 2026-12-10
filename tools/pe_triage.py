#!/usr/bin/env python3
"""Static PE triage: headers, identity, sections, imports, exports, version resource,
function table, RTTI names, strings and keyword evidence.

No external dependencies. Reads the file read-only and prints a text report to stdout.

    python tools/pe_triage.py <module.dll> [--min-string 6] [--max-strings 400]

Layers, cheapest first:
  1. headers + sections        -> packed or plain, which sections hold code
  2. compiler / identity       -> who built it, which family of runtime
  3. imports                   -> architecture map (audio, UI, threading, codecs)
  4. exports                   -> host-facing entry points
  5. version resource          -> product name, version, description
  6. function table (.pdata)   -> every function boundary on x64
  7. RTTI                      -> object model (MSVC type descriptors)
  8. strings                   -> field names, keys, error text, format magic
  9. keyword hits              -> per-subsystem evidence in one pass

`strings` are collected three ways: printable ASCII runs, UTF-16LE runs, and
length-prefixed Delphi AnsiStrings (a dword length immediately before the text).
Delphi modules store most of their literals that way and often not null-terminated,
so a plain run scan alone loses them.
"""

from __future__ import annotations

import argparse
import math
import re
import struct
import sys
from collections import Counter
from pathlib import Path

IMAGE_FILE_MACHINE = {
    0x014C: "i386",
    0x8664: "x64",
    0x01C0: "ARM",
    0xAA64: "ARM64",
}

PE32_MAGIC = 0x10B
PE32_PLUS_MAGIC = 0x20B

MACHINE_LABEL = dict(IMAGE_FILE_MACHINE)

RT_VERSION = 16

# Strings that identify the compiler family. Cheap byte search, no parsing.
COMPILER_MARKERS = [
    ("Delphi / Object Pascal", [b"System.SysUtils", b"System.Classes", b"Vcl.Controls", b"TForm", b"TMenuItem"]),
    ("Embarcadero RTL", [b"Embarcadero", b"CodeGear", b"Borland"]),
    ("MSVC C++", [b".?AV", b"msvcrt", b"api-ms-win-crt"]),
    ("Borland C++ (old)", [b"C++Builder", b"\x00borland"]),
]

# Keyword -> subsystem id from docs/re-notes/00-triage.md section 4.
KEYWORDS: list[tuple[str, str]] = [
    ("asio", "1 audio device"),
    ("wasapi", "1 audio device"),
    ("directsound", "1 audio device"),
    ("dsound", "1 audio device"),
    ("waveout", "1 audio device"),
    ("buffer length", "1 audio device"),
    ("sample rate", "1 audio device"),
    ("resampl", "1 audio device"),
    ("latency", "1/10 timing, PDC"),
    ("pdc", "10 PDC"),
    ("ppq", "4 clock"),
    ("tick", "4 clock"),
    ("swing", "7 swing"),
    ("groove", "7 swing"),
    ("quantiz", "2 sequencer"),
    ("tempo", "4 clock"),
    ("bpm", "4 clock"),
    ("pattern", "5 pattern"),
    ("playlist", "5 pattern"),
    ("piano roll", "2 sequencer"),
    ("automation", "5 pattern"),
    ("clip", "5 pattern"),
    ("mixer", "8 mixer"),
    ("insert", "8 mixer"),
    ("send", "8 mixer"),
    ("sidechain", "8 mixer"),
    ("routing", "8 mixer"),
    ("fader", "9 gain"),
    ("pan", "9 gain"),
    ("lufs", "11 metering"),
    ("rms", "11 metering"),
    ("peak", "11 metering"),
    ("vst", "12 plugin host"),
    ("clap", "12 plugin host"),
    ("wrapper", "12 plugin host"),
    ("preset", "13 instruments"),
    ("sysex", "20 midi"),
    ("midi", "20 midi"),
    ("honor", ""),  # placeholder guard, no hits expected
    ("reverb", "14 effects"),
    ("delay", "14 effects"),
    ("compressor", "14 effects"),
    ("limiter", "14 effects"),
    ("chorus", "14 effects"),
    ("phaser", "14 effects"),
    ("distortion", "14 effects"),
    ("flp", "18 project format"),
    ("project file", "18 project format"),
    ("flac", "19 export"),
    ("mp3", "19 export"),
    ("ogg", "19 export"),
    ("wav", "19 export"),
    ("dither", "19 export"),
    ("spectrum", "15 tools"),
    ("vocoder", "15 tools"),
    ("oscilloscope", "15 tools"),
    ("shortcut", "17 UI"),
    ("theme", "16 UI"),
    ("skin", "16 UI"),
    ("undo", "16 UI"),
    ("asio4all", "1 audio device"),
]


def _read_cstr(data: bytes, offset: int, limit: int = 512) -> str:
    if offset <= 0 or offset >= len(data):
        return ""
    end = data.find(b"\x00", offset, min(len(data), offset + limit))
    if end < 0:
        end = min(len(data), offset + limit)
    return data[offset:end].decode("latin-1", errors="replace")


def _entropy(block: bytes) -> float:
    if not block:
        return 0.0
    counts = Counter(block)
    total = len(block)
    return -sum((n / total) * math.log2(n / total) for n in counts.values())


class Pe:
    """Minimal PE reader covering what triage needs, plus PE32 and PE32+."""

    def __init__(self, data: bytes) -> None:
        self.data = data
        if data[:2] != b"MZ":
            raise ValueError("not a PE file: missing MZ header")
        e_lfanew = struct.unpack_from("<I", data, 0x3C)[0]
        if data[e_lfanew : e_lfanew + 4] != b"PE\x00\x00":
            raise ValueError("not a PE file: missing PE signature")
        self.nt_offset = e_lfanew
        coff = e_lfanew + 4
        (
            self.machine,
            self.section_count,
            self.timestamp,
            _sym_ptr,
            _sym_count,
            self.opt_header_size,
            self.characteristics,
        ) = struct.unpack_from("<HHIIIHH", data, coff)

        opt = coff + 20
        self.opt_magic = struct.unpack_from("<H", data, opt)[0]
        self.is_64 = self.opt_magic == PE32_PLUS_MAGIC
        # Layout diverges after BaseOfCode: PE32 has BaseOfData then a 4-byte ImageBase.
        base_off = opt + (24 if self.is_64 else 28)
        self.image_base = struct.unpack_from("<Q" if self.is_64 else "<I", data, base_off)[0]
        self.subsystem = struct.unpack_from("<H", data, opt + 68)[0]
        self.entry_point = struct.unpack_from("<I", data, opt + 16)[0]
        self.size_of_image = struct.unpack_from("<I", data, opt + 56)[0]

        dir_off = opt + (112 if self.is_64 else 96)
        self.dirs = []
        for i in range(16):
            rva, size = struct.unpack_from("<II", data, dir_off + i * 8)
            self.dirs.append((rva, size))

        self.sections = []
        sec = opt + self.opt_header_size
        for i in range(self.section_count):
            base = sec + i * 40
            name = data[base : base + 8].rstrip(b"\x00").decode("latin-1", errors="replace")
            (
                vsize,
                vaddr,
                raw_size,
                raw_ptr,
                _relocs,
                _lined,
                _reloc_count,
                _line_count,
                chars,
            ) = struct.unpack_from("<IIIIIIHHI", data, base + 8)
            self.sections.append(
                {
                    "name": name,
                    "vsize": vsize,
                    "vaddr": vaddr,
                    "raw_size": raw_size,
                    "raw_ptr": raw_ptr,
                    "chars": chars,
                }
            )

    def offset_from_rva(self, rva: int) -> int | None:
        for s in self.sections:
            span = max(s["vsize"], s["raw_size"])
            if s["vaddr"] <= rva < s["vaddr"] + span:
                delta = rva - s["vaddr"]
                if delta >= s["raw_size"]:
                    return None
                return s["raw_ptr"] + delta
        return None

    def section_at(self, rva: int) -> dict | None:
        for s in self.sections:
            span = max(s["vsize"], s["raw_size"])
            if s["vaddr"] <= rva < s["vaddr"] + span:
                return s
        return None

    def directory(self, index: int) -> tuple[int, int]:
        return self.dirs[index]

    def imports(self) -> list[tuple[str, list[str]]]:
        rva, size = self.directory(1)
        if rva == 0 or size == 0:
            return []
        base = self.offset_from_rva(rva)
        if base is None:
            return []
        out: list[tuple[str, list[str]]] = []
        thunk_size = 8 if self.is_64 else 4
        thunk_fmt = "<Q" if self.is_64 else "<I"
        ordinal_flag = 1 << (63 if self.is_64 else 31)
        index = 0
        while True:
            entry = base + index * 20
            if entry + 20 > len(self.data):
                break
            ilt, _ts, _fwd, name_rva, iat = struct.unpack_from("<IIIII", self.data, entry)
            if ilt == 0 and name_rva == 0 and iat == 0:
                break
            module = _read_cstr(self.data, self.offset_from_rva(name_rva) or 0)
            names: list[str] = []
            table_rva = ilt or iat
            table_off = self.offset_from_rva(table_rva) if table_rva else None
            if table_off is not None:
                cursor = table_off
                for _ in range(4096):
                    if cursor + thunk_size > len(self.data):
                        break
                    value = struct.unpack_from(thunk_fmt, self.data, cursor)[0]
                    if value == 0:
                        break
                    if value & ordinal_flag:
                        names.append(f"#{value & 0xFFFF}")
                    else:
                        hint_off = self.offset_from_rva(value & 0x7FFFFFFF)
                        if hint_off is None:
                            names.append("<unresolved>")
                        else:
                            names.append(_read_cstr(self.data, hint_off + 2))
                    cursor += thunk_size
            out.append((module, names))
            index += 1
        return out

    def import_slots(self) -> dict[int, str]:
        """Map every IAT slot RVA to 'module!symbol'. A call through the slot shows up as
        a rip-relative memory operand, so this is how import calls are attributed to code."""
        rva, size = self.directory(1)
        if rva == 0 or size == 0:
            return {}
        base = self.offset_from_rva(rva)
        if base is None:
            return {}
        out: dict[int, str] = {}
        thunk_size = 8 if self.is_64 else 4
        thunk_fmt = "<Q" if self.is_64 else "<I"
        ordinal_flag = 1 << (63 if self.is_64 else 31)
        index = 0
        while True:
            entry = base + index * 20
            if entry + 20 > len(self.data):
                break
            ilt, _ts, _fwd, name_rva, iat = struct.unpack_from("<IIIII", self.data, entry)
            if ilt == 0 and name_rva == 0 and iat == 0:
                break
            module = _read_cstr(self.data, self.offset_from_rva(name_rva) or 0)
            table_rva = ilt or iat
            table_off = self.offset_from_rva(table_rva) if table_rva else None
            if table_off is not None:
                cursor = table_off
                for slot in range(4096):
                    if cursor + thunk_size > len(self.data):
                        break
                    value = struct.unpack_from(thunk_fmt, self.data, cursor)[0]
                    if value == 0:
                        break
                    if value & ordinal_flag:
                        symbol = f"#{value & 0xFFFF}"
                    else:
                        hint_off = self.offset_from_rva(value & 0x7FFFFFFF)
                        symbol = _read_cstr(self.data, hint_off + 2) if hint_off is not None else "<unresolved>"
                    out[iat + slot * thunk_size] = f"{module}!{symbol}"
                    cursor += thunk_size
            index += 1
        return out

    def exports(self) -> list[str]:
        rva, size = self.directory(0)
        if rva == 0 or size == 0:
            return []
        base = self.offset_from_rva(rva)
        if base is None:
            return []
        (_flags, _ts, _major, _minor, name_rva, _ord_base, func_count, name_count, addr_rva, names_rva, _ord_rva) = (
            struct.unpack_from("<IIHHIIIIIII", self.data, base)
        )
        out = [f"<module name: {_read_cstr(self.data, self.offset_from_rva(name_rva) or 0)}>"]
        names_off = self.offset_from_rva(names_rva) if names_rva else None
        addr_off = self.offset_from_rva(addr_rva) if addr_rva else None
        ord_off = self.offset_from_rva(_ord_rva) if _ord_rva else None
        named = 0
        if names_off is not None and addr_off is not None and ord_off is not None:
            for i in range(min(name_count, 65536)):
                name_ptr = struct.unpack_from("<I", self.data, names_off + i * 4)[0]
                ordinal = struct.unpack_from("<H", self.data, ord_off + i * 2)[0]
                if ordinal >= func_count:
                    continue
                fn_name = _read_cstr(self.data, self.offset_from_rva(name_ptr) or 0)
                fn_rva = struct.unpack_from("<I", self.data, addr_off + ordinal * 4)[0]
                out.append(f"{fn_name}  rva=0x{fn_rva:x}")
                named += 1
        out.append(f"<entries={func_count} named={named}>")
        return out

    def rtti_names(self) -> list[str]:
        """MSVC type descriptor names: '.?AVClass@@' as a UTF-16 marker, 4 bytes apart."""
        found: set[str] = set()
        pattern = re.compile(rb"\.\?[AU]V([A-Za-z0-9_@?$]{2,60})\x00")
        for s in self.sections:
            raw = self.data[s["raw_ptr"] : s["raw_ptr"] + s["raw_size"]]
            for match in pattern.finditer(raw):
                name = match.group(1).decode("latin-1", errors="replace")
                name = name.replace("@@", "").replace("?", "")
                if name:
                    found.add(name)
        return sorted(found)

    def function_table(self) -> list[tuple[int, int]]:
        """Every RUNTIME_FUNCTION from the x64 exception directory: (begin_rva, end_rva)."""
        rva, size = self.directory(3)
        if rva == 0 or size < 12:
            return []
        base = self.offset_from_rva(rva)
        if base is None:
            return []
        out: list[tuple[int, int]] = []
        for i in range(min(size // 12, 2_000_000)):
            begin, end, _unwind = struct.unpack_from("<III", self.data, base + i * 12)
            if begin and end > begin:
                out.append((begin, end))
        return out


def resolve_indirection(pe: Pe, data: bytes, rva: int, hops: int = 8) -> tuple[int, int]:
    """Follow call gates to their real destination. Returns (final_rva, hops_taken).

    Two forms appear in this module's gate section:
      e9 <rel32>            jmp to another image address (intra-image gate)
      ff 25 <rel32>         jmp qword ptr [rip+rel32] (import gate, lands on an .idata slot)
    The import form stops on the slot: its contents are scrambled in this module, so the
    symbol name cannot be attached statically (see docs/re-notes/00-triage.md section 9).
    """
    taken = 0
    while taken < hops:
        offset = pe.offset_from_rva(rva)
        if offset is None or offset + 6 > len(data):
            break
        opcode = data[offset]
        if opcode == 0xE9:
            rva = rva + 5 + struct.unpack_from("<i", data, offset + 1)[0]
            taken += 1
            continue
        if opcode == 0xFF and data[offset + 1] == 0x25:
            rva = rva + 6 + struct.unpack_from("<i", data, offset + 2)[0]
            taken += 1
        break
    return rva, taken


# --- version resource ---------------------------------------------------------


def _res_dir_entries(data: bytes, start: int):
    """Yield (id, is_directory, offset_relative_to_resource_base)."""
    if start + 16 > len(data):
        return
    named, ids = struct.unpack_from("<HH", data, start + 12)
    for i in range(min(named + ids, 512)):
        entry = start + 16 + i * 8
        if entry + 8 > len(data):
            return
        name, offset = struct.unpack_from("<II", data, entry)
        yield name, bool(offset & 0x80000000), offset & 0x7FFFFFFF


def _version_blob(pe: Pe) -> bytes | None:
    rva, size = pe.directory(2)
    if rva == 0 or size == 0:
        return None
    base = pe.offset_from_rva(rva)
    if base is None:
        return None
    for type_id, is_dir, type_off in _res_dir_entries(pe.data, base):
        if not is_dir or type_id != RT_VERSION:
            continue
        for _name, name_dir, name_off in _res_dir_entries(pe.data, base + type_off):
            if not name_dir:
                continue
            for _lang, lang_dir, lang_off in _res_dir_entries(pe.data, base + name_off):
                if lang_dir:
                    continue
                entry = base + lang_off
                if entry + 16 > len(pe.data):
                    continue
                data_rva, data_size, _cp, _res = struct.unpack_from("<IIII", pe.data, entry)
                data_off = pe.offset_from_rva(data_rva)
                if data_off is None:
                    continue
                return pe.data[data_off : data_off + data_size]
    return None


VERSION_KEYS = (
    "CompanyName",
    "FileDescription",
    "FileVersion",
    "InternalName",
    "LegalCopyright",
    "OriginalFilename",
    "ProductName",
    "ProductVersion",
    "Comments",
)


def version_info(pe: Pe) -> dict[str, str]:
    blob = _version_blob(pe)
    if not blob:
        return {}
    out: dict[str, str] = {}
    sig = blob.find(b"\xbd\x04\xef\xfe")
    if sig >= 0 and sig + 52 <= len(blob):
        fv_ms, fv_ls, pv_ms, pv_ls = struct.unpack_from("<IIII", blob, sig + 8)
        out["FileVersion(fixed)"] = f"{fv_ms >> 16}.{fv_ms & 0xFFFF}.{fv_ls >> 16}.{fv_ls & 0xFFFF}"
        out["ProductVersion(fixed)"] = f"{pv_ms >> 16}.{pv_ms & 0xFFFF}.{pv_ls >> 16}.{pv_ls & 0xFFFF}"
    for key in VERSION_KEYS:
        pattern = key.encode("utf-16-le") + b"\x00\x00"
        pos = blob.find(pattern)
        if pos < 0:
            continue
        start = (pos + len(pattern) + 3) & ~3
        end = start
        while end + 1 < len(blob) and blob[end : end + 2] != b"\x00\x00":
            end += 2
        text = blob[start:end].decode("utf-16-le", errors="replace").strip()
        if text:
            out[key] = text
    return out


# --- strings ------------------------------------------------------------------

ASCII_RUN = re.compile(rb"[\x20-\x7e\t]{4,}")
UTF16_RUN = re.compile(rb"(?:[\x20-\x7e]\x00){4,}")
DELPHI_RUN = re.compile(rb"[\x20-\x7e]{3,400}")


def collect_strings(data: bytes, min_len: int) -> tuple[Counter, Counter]:
    """Return (all strings, length-prefixed Delphi strings)."""
    counts: Counter = Counter()
    for match in ASCII_RUN.finditer(data):
        text = match.group(0).decode("latin-1", errors="replace")
        if len(text) >= min_len:
            counts[text] += 1
    for match in UTF16_RUN.finditer(data):
        text = match.group(0).decode("utf-16-le", errors="replace")
        if len(text) >= min_len:
            counts[text] += 1

    delphi: Counter = Counter()
    for match in DELPHI_RUN.finditer(data):
        start = match.start()
        if start < 4:
            continue
        length = struct.unpack_from("<I", data, start - 4)[0]
        if 3 <= length <= len(match.group(0)):
            text = match.group(0)[:length].decode("latin-1", errors="replace")
            delphi[text] += 1
            if len(text) >= min_len:
                counts[text] += 1
    return counts, delphi


# Keywords that are substrings of ordinary words need both boundaries, or the count is
# noise ("pan" matching "Panel", "rms" matching "FormState").
STRICT_KEYWORDS = {"pan", "rms", "ogg", "dsound"}


def keyword_hits(counts: Counter, examples: int = 4) -> list[tuple[str, str, int, list[str]]]:
    uniq = sorted({s.lower(): s for s in counts}.items())
    out: list[tuple[str, str, int, list[str]]] = []
    for keyword, tag in KEYWORDS:
        if not tag:
            continue
        pattern = re.compile(r"(?<![a-z])" + re.escape(keyword) + (r"(?![a-z])" if keyword in STRICT_KEYWORDS else ""))
        hits = [original for lowered, original in uniq if pattern.search(lowered)]
        out.append((keyword, tag, len(hits), [h[:70] for h in hits[:examples]]))
    return out


def short_keys(delphi: Counter, lo: int = 3, hi: int = 9) -> list[tuple[str, int]]:
    """Short length-prefixed literals: the shape of format magic and option keys."""
    found: Counter = Counter()
    for text, count in delphi.items():
        if lo <= len(text) <= hi and text.isalnum():
            found[text] += count
    return found.most_common(120)


def compiler_verdict(data: bytes) -> list[str]:
    verdict: list[str] = []
    for family, markers in COMPILER_MARKERS:
        if all(marker in data for marker in markers[:2]):
            verdict.append(family)
    return verdict


# Delphi RTTI and published form data leak the unit and class names of the original
# source tree: "FlpLoad.TFlpChannel", "il.MsgSignal.TMsgSignal", "forms.prarpform".
UNIT_CLASS = re.compile(r"([A-Z][A-Za-z0-9_]{1,24})\.T([A-Z][A-Za-z0-9_]{1,40})")
FORM_PATH = re.compile(r"\bforms\.([a-z][a-z0-9_]{2,40})")


def unit_map(counts: Counter) -> dict[str, set[str]]:
    units: dict[str, set[str]] = {}
    for text in counts:
        for match in UNIT_CLASS.finditer(text):
            unit, cls = match.group(1), match.group(2)
            if unit in ("System", "Vcl", "Winapi", "Data", "Xml", "Tests"):
                continue
            # RTTI fragments carry trailing digits (TMixVoice404); the class name ends
            # at the last letter.
            cls = re.sub(r"\d+$", "", cls)
            if cls:
                units.setdefault(unit, set()).add("T" + cls)
    return units


def form_names(counts: Counter) -> list[str]:
    found: set[str] = set()
    for text in counts:
        for match in FORM_PATH.finditer(text):
            found.add(match.group(1))
    return sorted(found)


def report(path: Path, data: bytes, min_len: int, max_items: int) -> str:
    pe = Pe(data)
    lines: list[str] = []
    add = lines.append

    add(f"file            {path.name}")
    add(f"size            {len(data)} bytes")
    add(f"machine         {MACHINE_LABEL.get(pe.machine, hex(pe.machine))}")
    add(f"pe magic        {hex(pe.opt_magic)} ({'PE32+' if pe.is_64 else 'PE32'})")
    add(f"image base      {hex(pe.image_base)}")
    add(f"subsystem       {pe.subsystem}")
    add(f"entry point     rva=0x{pe.entry_point:x}  va=0x{pe.image_base + pe.entry_point:x}")
    add(f"timestamp       {pe.timestamp} (0x{pe.timestamp:08x})")
    add(f"size of image   {pe.size_of_image}")
    add("")

    add("== compiler / runtime family ==")
    verdict = compiler_verdict(data)
    for family in verdict or ["<no marker matched>"]:
        add(f"  {family}")
    add("")

    add("== sections ==")
    for s in pe.sections:
        raw = data[s["raw_ptr"] : s["raw_ptr"] + s["raw_size"]]
        add(
            f"  {s['name']:<9} vaddr=0x{s['vaddr']:08x} vsize={s['vsize']:<9} "
            f"raw={s['raw_size']:<9} entropy={_entropy(raw):.2f}"
        )
    add("")

    add("== imports by module ==")
    imports = pe.imports()
    for module, names in imports:
        add(f"  {module}  ({len(names)} symbols)")
        for name in names[:40]:
            add(f"      {name}")
        if len(names) > 40:
            add(f"      ... {len(names) - 40} more")
    if not imports:
        add("  <none>")
    add("")

    add("== exports ==")
    exports = pe.exports()
    for name in exports[:600]:
        add(f"  {name}")
    if len(exports) > 600:
        add(f"  ... {len(exports) - 600} more")
    if not exports:
        add("  <none>")
    add("")

    add("== version resource ==")
    version = version_info(pe)
    if version:
        for key, value in version.items():
            add(f"  {key:<24} {value}")
    else:
        add("  <none found>")
    add("")

    add("== function table (.pdata) ==")
    functions = pe.function_table()
    if functions:
        covered = sum(end - begin for begin, end in functions)
        sizes = Counter(end - begin for begin, end in functions)
        buckets = [(16, ""), (64, ""), (256, ""), (1024, ""), (4096, "")]
        add(f"  functions           {len(functions)}")
        add(f"  code covered        {covered} bytes")
        add(f"  rva range           0x{min(f[0] for f in functions):x} .. 0x{max(f[1] for f in functions):x}")
        for limit, _ in buckets:
            add(f"    <= {limit:<5} bytes      {sum(n for size, n in sizes.items() if size <= limit)}")
        add(f"    >  4096 bytes      {sum(n for size, n in sizes.items() if size > 4096)}")
        by_section: Counter = Counter()
        for begin, _end in functions:
            section = pe.section_at(begin)
            by_section[section["name"] if section else "?"] += 1
        for name, count in by_section.most_common():
            add(f"    in {name:<9} {count}")
        add("  largest functions (rva, size):")
        for begin, end in sorted(functions, key=lambda f: f[1] - f[0], reverse=True)[:15]:
            section = pe.section_at(begin)
            add(f"    0x{begin:08x}  {end - begin:<8} {(section['name'] if section else '?')}")
    else:
        add("  <none found>")
    add("")

    add("== rtti class candidates ==")
    rtti = pe.rtti_names()
    for name in rtti:
        add(f"  {name}")
    if not rtti:
        add("  <none found>")
    add("")

    counts, delphi = collect_strings(data, min_len)
    ranked = [text for text, _ in counts.most_common(max_items)]
    add(f"== strings (top {len(ranked)} by repeat count, min length {min_len}) ==")
    add(f"  distinct strings    {len(counts)}")
    add(f"  length-prefixed     {len(delphi)}")
    for text in ranked:
        add(f"  {text[:200]}")
    add("")

    add("== keyword evidence ==")
    add("  keyword                subsystem                 hits  examples")
    for keyword, tag, hit_count, samples in keyword_hits(counts):
        add(f"  {keyword:<22} {tag:<25} {hit_count:<5}")
        for sample in samples:
            add(f"      {sample}")
    add("")

    keys = short_keys(delphi)
    add(f"== short length-prefixed keys ({len(keys)}) ==")
    for text, count in keys:
        add(f"  {text:<10} x{count}")
    if not keys:
        add("  <none>")
    add("")

    units = unit_map(counts)
    add(f"== units / classes from RTTI strings ({len(units)} units) ==")
    for unit, classes in sorted(units.items(), key=lambda kv: (-len(kv[1]), kv[0])):
        add(f"  {unit:<24} ({len(classes):<3}) {', '.join(sorted(classes)[:10])}")
    if not units:
        add("  <none>")
    add("")

    forms = form_names(counts)
    add(f"== form names from published paths ({len(forms)}) ==")
    for name in forms:
        add(f"  {name}")
    if not forms:
        add("  <none>")
    add("")

    return "\n".join(lines)


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description="Static PE triage report.")
    parser.add_argument("module", type=Path)
    parser.add_argument("--min-string", type=int, default=6)
    parser.add_argument("--max-strings", type=int, default=400)
    args = parser.parse_args(argv)

    if not args.module.is_file():
        print(f"error: no such file: {args.module}", file=sys.stderr)
        return 2
    try:
        data = args.module.read_bytes()
        text = report(args.module, data, args.min_string, args.max_strings)
    except (ValueError, struct.error) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    print(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
