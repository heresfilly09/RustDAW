# Host lifetime trace

Status: **verified** on the reference DAW, 2026-12-09.

Result: **create does not return while the FL window is open.** It returned 0
only after `WM_CLOSE` closed the window. A slot 0 then ran for 1.089 s and the
process exited.

Evidence: `dumps/lifetime-trace-frida.jsonl`. Host:
`C:\Program Files\the original vendor\the reference DAW 2026\reference-host.exe`.

The JSONL log records create and A slot 0. It has no window event. The window
was seen by PowerShell `Get-Process` (title `the reference DAW 2026`, responding), and
`WM_CLOSE` was sent from a separate PowerShell helper. The window state is an
external observation, not a logged event.

## cdb did not work

`cdb.exe` 10.0.26100.6584 is installed. reference-host exits under cdb before it reaches
`CreateEngineInstance`; a cdb run with no breakpoints also exits. This looks
like debugger detection, but another cdb or launch issue is not excluded. The
cdb setup (`tools/trace-host-lifetime.wds` and `.ps1`) is kept for reference
with a warning, but it cannot trace this build.

## Working trace

Frida injects into the normal process, so reference-host runs. The hook is on the engine
export after the host resolves it with `GetProcAddress`.

```powershell
py -3 -m pip install --user frida
py -3 tools/trace-host-lifetime-frida.py
```

Close the reference DAW to finish. The script writes `tools/lifetime-frida.log`.

## Timeline

| Event | Value |
|-------|-------|
| `CREATE_ENTRY` | engine export entered |
| Window | `the reference DAW 2026`, open and responding |
| `WM_CLOSE` | sent to the main window; handle became 0 |
| `CREATE_RETURN` | 11,103 ms after entry; return value 0 |
| `INSTANCE` | A object `0x5616590`; slot 0 `0x63bc2ea0` |
| `SLOT0_CALL` | immediately after create returned |
| `SLOT0_RETURN` | 1,089 ms later |
| `DETACHED` | `process-terminated` |

The return value 0 is accepted by the host. The host then calls A slot 0, tears
down the engine, and exits.

## Reading

- The create call blocked while the window was open. It did not return early.
- The return came after the window closed. This supports the lifetime model in
  `04-engine-instance.md`: the app runs inside `CreateEngineInstance`.
- One run is evidence for this build. A second run is not done.
