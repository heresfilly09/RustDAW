# reference/

The reference module lives here for analysis. This folder is committed on purpose, so the
repository **must stay private** — `FLEngine_x64.dll` is third-party code and publishing it
would be distribution.

Rule: if this repository ever goes public, remove `reference/*.dll` from the working tree and
from history first.

## What is in here

| Field | Value |
|-------|-------|
| File | `FLEngine_x64.dll` |
| Product | FL Studio 26.1.0.5530 (Image-Line) |
| Size | 26,907,128 bytes |
| MD5 | `60a4e5191250b2f4dbaf33c1bc11ca7b` |
| Compiler | Delphi / Object Pascal, x64 |

Findings: `docs/re-notes/00-triage.md` and `docs/re-notes/01-module-shell.md`.

## Re-run the triage

```
python tools/pe_triage.py reference/FLEngine_x64.dll > docs/re-notes/dumps/engine.triage.txt
.venv/bin/python tools/disasm_at.py reference/FLEngine_x64.dll --rva 0xf729d0 \
    > docs/re-notes/dumps/export-createfruityinstance.disasm.txt
```
