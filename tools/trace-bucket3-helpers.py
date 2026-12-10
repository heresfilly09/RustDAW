"""Trace the two bucket-3 DSP helpers under the reference host.

The bucket-3 callback 0x27A330 calls two global pointers:
  0x11D8BD0 -> writable cell 0x11EA830 -> dsp_ippv2_x64.dll!ippsSin_64f_A50
  0x11DB388 -> writable cell 0x11EAC60 -> dsp_ippv2_x64.dll!ippsThreshold_LT_64f_I

On disk each slot holds a relocated VA. The cell is zero at load and is
filled with the module function during startup. This trace logs the slot,
the cell, the resolved target and its module RVA, and hooks the target to
record its return address.

    MSYS2_ARG_CONV_EXCL='*' py -3 tools/trace-bucket3-helpers.py --seconds 12 \
        --host-arg /R --host-arg /Ewav --host-arg '/F<folder with one project>'

Writes JSON lines to %TEMP%/bucket3-helpers.log unless --log is given.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import tempfile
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

let installed = false;
let engine = null;
const INSTALLED_ENGINE = ["FL", "Engine", "_x64.dll"].join("");

function globalExport(name) {
    if (Module.getGlobalExportByName) return Module.getGlobalExportByName(name);
    return Module.getExportByName(null, name);
}

function findEngine() {
    return Process.findModuleByName("reference-engine.dll") ||
        Process.findModuleByName(INSTALLED_ENGINE);
}

function install() {
    if (installed) return true;
    engine = findEngine();
    if (engine === null) return false;
    installed = true;
    ev("ENGINE", { base: engine.base.toString(), size: engine.size });
    function rva(x) { return engine.base.add(x); }

    function readPtr(p) {
        try { return p.readPointer(); } catch (e) { return ptr(0); }
    }
    function moduleOf(p) {
        try {
            const m = Process.findModuleByAddress(p);
            return m === null ? null : {
                name: m.name, base: m.base.toString(), rva: p.sub(m.base).toString()
            };
        } catch (e) { return null; }
    }
    function rangeOf(p) {
        try {
            const r = Process.findRangeByAddress(p);
            return r === null ? null : {
                base: r.base.toString(), size: r.size, prot: r.protection
            };
        } catch (e) { return null; }
    }
    function hex(p, n) {
        try {
            const bytes = new Uint8Array(p.readByteArray(n));
            return Array.from(bytes).map(b => b.toString(16).padStart(2, "0")).join(" ");
        } catch (e) { return null; }
    }

    const SLOTS = [
        ["sine", 0x11D8BD0, "ippsSin_64f_A50"],
        ["threshold", 0x11DB388, "ippsThreshold_LT_64f_I"]
    ];
    const hooked = {};

    function slots(tag) {
        for (const entry of SLOTS) {
            const name = entry[0];
            const slot = rva(entry[1]);
            const v1 = readPtr(slot);
            const v2 = v1.isNull() ? ptr(0) : readPtr(v1);
            ev("SLOT", {
                tag: tag, name: name, export: entry[2], slot: slot.toString(),
                cell: v1.toString(), cell_module: moduleOf(v1), cell_range: rangeOf(v1),
                cell_hex: hex(v1, 16),
                target: v2.toString(), target_module: moduleOf(v2),
                target_range: rangeOf(v2), target_hex: hex(v2, 32)
            });
            if (!v2.isNull() && !hooked[name]) {
                const range = rangeOf(v2);
                if (range !== null && /x/i.test(range.prot)) {
                    hooked[name] = true;
                    try {
                        Interceptor.attach(v2, {
                            onEnter: function (args) {
                                ev("HELPER", {
                                    name: name, export: entry[2], addr: v2.toString(),
                                    rcx: args[0].toString(),
                                    rdx: args[1].toString(),
                                    r8: args[2].toString(),
                                    ret: this.returnAddress.toString(),
                                    ret_rva: this.returnAddress.sub(engine.base).toString()
                                });
                            },
                            onLeave: function () { ev("HELPER_RET", { name: name }); }
                        });
                        ev("HELPER_HOOK", { name: name, addr: v2.toString() });
                    } catch (e) {
                        ev("HELPER_HOOK_ERROR", { name: name, msg: String(e) });
                    }
                }
            }
        }
    }

    slots("install");
    [1000, 3000, 6000].forEach(ms => setTimeout(() => slots("timer" + ms), ms));

    ev("READY");
    return true;
}

function hookLoader() {
    try {
        const ldr = globalExport("LdrLoadDll");
        Interceptor.attach(ldr, {
            onLeave: function () {
                install();
            }
        });
    } catch (e) {
        ev("LOADER_HOOK_ERROR", { msg: String(e) });
    }
}

hookLoader();

if (!install()) {
    ev("WAIT_ENGINE");
    try {
        Process.attachModuleObserver({
            onAdded(module) {
                if (module.name === "reference-engine.dll" || module.name === INSTALLED_ENGINE) install();
            }
        });
    } catch (e) {
        ev("OBSERVER_ERROR", { msg: String(e) });
    }
    const timer = setInterval(function () {
        if (install()) clearInterval(timer);
    }, 100);
}
"""


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--host",
        default=r"C:\Users\user\RustDAW\reference\reference-host.exe",
        help="reference-host.exe path",
    )
    parser.add_argument(
        "--log",
        default=str(Path(tempfile.gettempdir()) / "bucket3-helpers.log"),
        help="JSONL log path",
    )
    parser.add_argument("--seconds", type=int, default=20, help="run time before kill")
    parser.add_argument(
        "--host-arg",
        action="append",
        default=[],
        help="argument passed to the host; repeat for more (for example /R, /Ewav)",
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
            emit(
                {
                    "event": "ERROR",
                    "msg": message.get("description", "Frida error"),
                    "stack": message.get("stack"),
                }
            )

    device = frida.get_local_device()
    argv = [host, *args.host_arg]
    pid = device.spawn(argv, cwd=os.path.dirname(host))
    emit({"event": "SPAWN", "pid": pid, "argv": argv[1:]})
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

    deadline = time.time() + args.seconds
    try:
        while time.time() < deadline and not detached.wait(1.0):
            pass
    except KeyboardInterrupt:
        emit({"event": "INTERRUPTED", "pid": pid})
    finally:
        try:
            device.kill(pid)
            emit({"event": "KILLED", "pid": pid})
        except Exception as exc:  # noqa: BLE001 - report and continue
            emit({"event": "KILL_ERROR", "msg": str(exc)})
        with lock:
            log.close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
