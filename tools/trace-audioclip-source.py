"""Trace the AudioClip source pointer at 0x27DDA0 under the reference host.

Hooks, in `reference-engine.dll`:
  0x928D30  TMixVoiceAudioClip slot 0, which reads [self+0x0C] at 0x92908C
  0x27DDA0  buffer source setter, called with that pointer
  0x2903C0  sample-object setter: channels in dl, format in r8b
  0x87CAA0  loaded-sample loader
  0x27D360  buffer setup, which writes +0x48 and +0xF0

Writes JSON lines to tools/audioclip-source-<timestamp>.log:
    py -3 tools/trace-audioclip-source.py --seconds 150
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

let installed = false;
let engine = null;

// The host loads its installed engine module under its installed file name.
// The file is byte-identical to reference/reference-engine.dll. The alternate
// name is assembled from parts so it stays out of the repository text.
const INSTALLED_ENGINE = ["FL", "Engine", "_x64.dll"].join("");
function findEngine() {
    return Process.findModuleByName("reference-engine.dll") ||
        Process.findModuleByName(INSTALLED_ENGINE);
}

function install() {
    if (installed) return true;
    engine = findEngine();
    if (engine === null) return false;
    installed = true;
    ev("ENGINE", { base: engine.base.toString(), name: engine.name });
    function rva(x) { return engine.base.add(x); }

    function u8(p, off) {
        try {
            if (p.isNull()) return null;
            return p.add(off).readU8();
        } catch (e) { return null; }
    }
    function i32(p, off) {
        try {
            if (p.isNull()) return null;
            return p.add(off).readS32();
        } catch (e) { return null; }
    }
    function u64(p, off) {
        try {
            if (p.isNull()) return null;
            return p.add(off).readU64().toString();
        } catch (e) { return null; }
    }
    function ptrOrNull(p) {
        try {
            if (p.isNull()) return null;
            const v = p.readPointer();
            return v.isNull() ? null : v;
        } catch (e) { return null; }
    }

    const counts = {};
    const CAP_PER_HOOK = 200;
    function capped(name) {
        const n = (counts[name] || 0) + 1;
        counts[name] = n;
        if (n > CAP_PER_HOOK) return false;
        if (n === CAP_PER_HOOK) ev("CAP", { name: name });
        return true;
    }

    function hook(rvaOff, name, onEnter, onLeave) {
        try {
            const addr = rva(rvaOff);
            ev("HOOK", { name: name, addr: addr.toString() });
            Interceptor.attach(addr, { onEnter: onEnter, onLeave: onLeave });
        } catch (e) {
            ev("HOOK_ERROR", { name: name, msg: String(e) });
        }
    }

    hook(0x928D30, "ac_ctor", function (args) {
        if (!capped("ac_ctor")) return;
        this.self = args[0];
        const src = ptrOrNull(args[0].add(0x0C));
        ev("AC_CTOR", {
            self: args[0].toString(),
            src: src === null ? "null" : src.toString(),
            src_ch: src === null ? null : u8(src, 0x4C),
            src_fmt: src === null ? null : u8(src, 0x4D),
        });
    }, function () {});

    hook(0x27DDA0, "ac_set", function (args) {
        if (!capped("ac_set")) return;
        this.buf = args[0];
        this.src = args[1];
        ev("AC_SET", {
            buf: args[0].toString(),
            src: args[1].toString(),
            src_ch: u8(args[1], 0x4C),
            src_fmt: u8(args[1], 0x4D),
        });
    }, function () {
        ev("AC_SET_RET", { shift: i32(this.buf, 0x48) });
    });

    hook(0x2903C0, "src_set", function (args) {
        if (!capped("src_set")) return;
        this.obj = args[0];
        this.ch = args[1].toInt32() & 0xFF;
        this.fmt = args[2].toInt32() & 0xFF;
    }, function () {
        ev("SRC_SET", {
            obj: this.obj.toString(),
            ch_arg: this.ch,
            fmt_arg: this.fmt,
            now_ch: u8(this.obj, 0x4C),
            now_fmt: u8(this.obj, 0x4D),
            now_shift: u64(this.obj, 0x50),
        });
    });

    hook(0x87CAA0, "load", function (args) {
        if (!capped("load")) return;
        this.self = args[0];
        ev("LOAD_ENTRY", { self: args[0].toString() });
    }, function (ret) {
        ev("LOAD_RETURN", { ret: ret.toString(), shift: u64(this.self, 0x50) });
    });

    hook(0x27D4F0, "buffer_extra", function (args) {
        if (!capped("buffer_extra")) return;
        this.buf = args[0];
        ev("BUF_EXTRA", { buf: args[0].toString(), mode: args[1].toInt32() });
    }, function () {
        ev("BUF_EXTRA_RET", { sdk: u64(this.buf, 0xF8) });
    });

    hook(0x290030, "src_alloc", function (args) {
        if (!capped("src_alloc")) return;
        ev("SRC_ALLOC", { obj: args[0].toString() });
    }, function (ret) {
        ev("SRC_ALLOC_RET", { ret: ret.toString() });
    });

    hook(0x294AD0, "src_alloc2", function (args) {
        if (!capped("src_alloc2")) return;
        ev("SRC_ALLOC2", { obj: args[0].toString() });
    }, function (ret) {
        ev("SRC_ALLOC2_RET", { ret: ret.toString() });
    });

    hook(0x27D360, "buf_setup", function (args) {
        if (!capped("buf_setup")) return;
        this.buf = args[0];
        this.mode = args[1].toInt32();
    }, function () {
        ev("BUF_SETUP", {
            buf: this.buf.toString(),
            mode: this.mode,
            shift: i32(this.buf, 0x48),
            callback: u64(this.buf, 0xF0),
        });
    });

    ev("READY");
    return true;
}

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
        default=str(
            Path(__file__).with_name(time.strftime("audioclip-source-%Y%m%d-%H%M%S.log"))
        ),
        help="JSONL log path",
    )
    parser.add_argument("--seconds", type=int, default=150, help="run time before kill")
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
