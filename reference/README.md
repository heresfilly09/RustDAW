# reference/

This folder holds reference binaries for local analysis only. **Nothing in this folder is tracked by git.**

Place the reference engine DLL and any additional binaries here for RE work. The tools in `tools/` expect them at these paths.

## Expected files

| File | Description |
|------|-------------|
| `reference-engine.dll` | The reference DAW engine module (x64 Delphi) |
| `reference-host.exe` | The reference DAW host executable |
| `Plugins/` | Built-in plugin DLLs |
| `VST2/` | VSTi bridge DLLs |

## Re-run the triage

```
python tools/pe_triage.py reference/reference-engine.dll > docs/re-notes/dumps/engine.triage.txt
```

Findings: `docs/re-notes/00-triage.md` and `docs/re-notes/01-module-shell.md`.
