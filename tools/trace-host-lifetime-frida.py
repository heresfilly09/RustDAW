"""Trace reference-host's CreateEngineInstance lifetime without a debugger.

Spawns reference-host.exe under Frida, hooks reference-engine!CreateEngineInstance, then hooks
the returned A object's slot 0. Writes JSON lines to tools/lifetime-frida.log.

Run:
    py -3 tools/trace-host-lifetime-frida.py
    py -3 tools/trace-host-lifetime-frida.py --host "C:\\path\\reference-host.exe"

Close the reference DAW to finish the trace.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import threading
import time
from pathlib import Path

try:
    import frida
except ImportError:
    print("frida is not installed. Run: py -3 -m pip install --user frida", file=sys.stderr)
    raise SystemExit(2)

JS = r"""
function ev(event, extra) {
    send(Object.assign({ event: event, ts: Date.now() }, extra || {}));
}

ev("SCRIPT_LOADED");
const host = Process.mainModule;
ev("HOST", { name: host.name, base: host.base.toString(), size: host.size });

let createHooked = false;
function hookCreateAt(addr, source) {
    if (createHooked || addr === null) return;
    createHooked = true;
    ev("CREATE_HOOK", { addr: addr.toString(), source: source });
    Interceptor.attach(addr, {
        onEnter(args) {
            this.args = args;
            this.outPtr = args[3];
            this.t0 = Date.now();
            ev("CREATE_ENTRY");
        },
        onLeave(retval) {
            ev("CREATE_RETURN", { dtms: Date.now() - this.t0, ret: retval.toInt32() });
            try {
                const inst = this.outPtr.readPointer();
                if (!inst.isNull()) {
                    const vt = inst.readPointer();
                    const slot0 = vt.readPointer();
                    ev("INSTANCE", { inst: inst.toString(), slot0: slot0.toString() });
                    Interceptor.attach(slot0, {
                        onEnter() { this.t0 = Date.now(); ev("SLOT0_CALL"); },
                        onLeave() { ev("SLOT0_RETURN", { dtms: Date.now() - this.t0 }); }
                    });
                }
            } catch (e) {
                ev("ERROR", { stage: "instance", msg: String(e) });
            }
        }
    });
}

const k32 = Process.getModuleByName("kernel32.dll");
Interceptor.attach(k32.getExportByName("GetProcAddress"), {
    onEnter(args) {
        try { this.name = args[1].readAnsiString(); } catch (e) { this.name = null; }
    },
    onLeave(retval) {
        if (this.name === "CreateEngineInstance") {
            ev("GETPROC", { addr: retval.toString() });
            hookCreateAt(retval, "GetProcAddress");
        }
    }
});

const engine = Process.findModuleByName("reference-engine.dll");
if (engine !== null) {
    const create = engine.findExportByName("CreateEngineInstance");
    ev("ENGINE", { base: engine.base.toString(), export: create === null ? "missing" : create.toString() });
    hookCreateAt(create, "export");
}
"""


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--host",
        default=r"C:\Program Files\the original vendor\the reference DAW 2026\reference-host.exe",
        help="reference-host.exe path",
    )
    parser.add_argument(
        "--log",
        default=str(Path(__file__).with_name("lifetime-frida.log")),
        help="JSONL log path",
    )
    args = parser.parse_args()

    host = os.path.abspath(args.host)
    if not os.path.isfile(host):
        print(f"host not found: {host}", file=sys.stderr)
        return 2

    log_path = Path(args.log)
    log_path.parent.mkdir(parents=True, exist_ok=True)
    log = open(log_path, "w", encoding="utf-8", buffering=1)
    lock = threading.Lock()
    detached = threading.Event()

    def emit(record: dict) -> None:
        line = json.dumps(record)
        print(line, flush=True)
        with lock:
            log.write(line + "\n")

    def on_message(message, data) -> None:
        if message.get("type") == "send":
            payload = message.get("payload", {})
            emit(payload if isinstance(payload, dict) else {"event": "MESSAGE", "value": payload})
        elif message.get("type") == "error":
            emit({"event": "ERROR", "msg": message.get("description", "Frida error")})

    device = frida.get_local_device()
    pid = device.spawn([host], cwd=os.path.dirname(host))
    emit({"event": "SPAWN", "pid": pid, "host": host})
    session = device.attach(pid)
    session.on(
        "detached",
        lambda reason, crash: (
            emit({"event": "DETACHED", "reason": str(reason), "crash": str(crash)}),
            detached.set(),
        ),
    )
    script = session.create_script(JS)
    script.on("message", on_message)
    script.load()
    device.resume(pid)
    emit({"event": "RESUMED", "pid": pid})

    try:
        while not detached.wait(1.0):
            if not any(p.pid == pid for p in device.enumerate_processes()):
                emit({"event": "PROCESS_GONE", "pid": pid})
                break
    except KeyboardInterrupt:
        emit({"event": "INTERRUPTED", "pid": pid})
    finally:
        with lock:
            log.close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
