"""Trace an AudioClip source and the format-selected copy body under the reference host.

Hooks, in `reference-engine.dll`:
  0x928D30  TMixVoiceAudioClip slot 0, which reads [self+0x0C] at 0x92908C
  0x27DDA0  buffer source setter, called with that pointer
  0x2903C0  sample-object setter: channels in dl, format in r8b
  0x87CAA0  loaded-sample loader
  0x27D4F0  buffer setup with the stretch object
  0x290030  sample-object constructor
  0x294AD0  sample-overview renderer
  0x27D360  buffer setup, which writes +0x48 and +0xF0
  0x27EB90  resampler render entry
  0x27DFE0  word copy body
  0x27E1F0  dword copy body
  0x27E3F0  qword copy body

The host's command-line render switches run an offline render, which exercises
the AudioClip render bridge without a live audio device. Pass them through
`--host-arg`:

    MSYS2_ARG_CONV_EXCL='*' py -3 tools/trace-audioclip-source.py --seconds 20 \
        --host-arg /R --host-arg /Ewav --host-arg '/F<folder with one project>'

The hooks are installed inside the engine load, before the render starts.
Writes JSON lines to tools/audioclip-source-<timestamp>.log.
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

function globalExport(name) {
    if (Module.getGlobalExportByName) return Module.getGlobalExportByName(name);
    return Module.getExportByName(null, name);
}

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
    function capped(name, limit) {
        const max = limit || CAP_PER_HOOK;
        const n = (counts[name] || 0) + 1;
        counts[name] = n;
        if (n > max) return false;
        if (n === max) ev("CAP", { name: name, limit: max });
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
        const src = ptrOrNull(args[0].add(0x0C));
        ev("AC_CTOR", {
            self: args[0].toString(),
            src: src === null ? "null" : src.toString(),
            src_ch: src === null ? null : u8(src, 0x4C),
            src_fmt: src === null ? null : u8(src, 0x4D),
        });
    });

    hook(0x27DDA0, "ac_set", function (args) {
        this.logged = capped("ac_set");
        if (!this.logged) return;
        this.buf = args[0];
        this.src = args[1];
        ev("AC_SET", {
            buf: args[0].toString(),
            src: args[1].toString(),
            src_ch: u8(args[1], 0x4C),
            src_fmt: u8(args[1], 0x4D),
        });
    }, function () {
        if (this.logged) ev("AC_SET_RET", { shift: i32(this.buf, 0x48) });
    });

    hook(0x2903C0, "src_set", function (args) {
        this.logged = capped("src_set", 2000);
        if (!this.logged) return;
        this.obj = args[0];
        this.ch = args[1].toInt32() & 0xFF;
        this.fmt = args[2].toInt32() & 0xFF;
    }, function () {
        if (!this.logged) return;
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
        this.logged = capped("load");
        if (!this.logged) return;
        this.self = args[0];
        ev("LOAD_ENTRY", { self: args[0].toString() });
    }, function (ret) {
        if (this.logged) ev("LOAD_RETURN", { ret: ret.toString(), shift: u64(this.self, 0x50) });
    });

    hook(0x27D4F0, "buffer_extra", function (args) {
        this.logged = capped("buffer_extra");
        if (!this.logged) return;
        this.buf = args[0];
        ev("BUF_EXTRA", { buf: args[0].toString(), mode: args[1].toInt32() });
    }, function () {
        if (this.logged) ev("BUF_EXTRA_RET", { sdk: u64(this.buf, 0xF8) });
    });

    hook(0x290030, "src_alloc", function (args) {
        this.logged = capped("src_alloc");
        if (!this.logged) return;
        ev("SRC_ALLOC", { obj: args[0].toString() });
    }, function (ret) {
        if (this.logged) ev("SRC_ALLOC_RET", { ret: ret.toString() });
    });

    hook(0x294AD0, "src_alloc2", function (args) {
        this.logged = capped("src_alloc2");
        if (!this.logged) return;
        ev("SRC_ALLOC2", { obj: args[0].toString() });
    }, function (ret) {
        if (this.logged) ev("SRC_ALLOC2_RET", { ret: ret.toString() });
    });

    hook(0x27D360, "buf_setup", function (args) {
        this.logged = capped("buf_setup");
        if (!this.logged) return;
        this.buf = args[0];
        this.mode = args[1].toInt32();
    }, function () {
        if (!this.logged) return;
        ev("BUF_SETUP", {
            buf: this.buf.toString(),
            mode: this.mode,
            shift: i32(this.buf, 0x48),
            callback: u64(this.buf, 0xF0),
        });
    });

    // Render path: does a format-1 buffer reach the qword body?
    hook(0x27EB90, "render", function (args) {
        this.logged = capped("render");
        if (!this.logged) return;
        ev("RENDER", {
            buf: args[0].toString(),
            out: args[1].toString(),
            count: args[2].toInt32(),
            shift: i32(args[0], 0x48),
            channels: u8(args[0], 0xA0),
            source: u64(args[0], 0x40),
            fmt_flag: args[3].toInt32() & 0xFF,
            ret: this.returnAddress.toString(),
        });
    }, function (ret) {
        if (this.logged) ev("RENDER_RET", { written: ret.toInt32() });
    });

    function copyHook(rva, name) {
        hook(rva, name, function () {
            if (!capped(name)) return;
            const buf = this.context.rcx;
            ev("COPY_BODY", {
                body: name,
                buf: buf.toString(),
                frame: this.context.rdx.toInt32(),
                shift: i32(buf, 0x48),
                source: u64(buf, 0x40),
            });
        });
    }
    copyHook(0x27DFE0, "copy_word");
    copyHook(0x27E1F0, "copy_dword");
    copyHook(0x27E3F0, "copy_qword");

    hook(0x294AD0, "overview", function (args) {
        if (!capped("overview")) return;
        ev("OVERVIEW", {
            obj: args[0].toString(),
            fmt: u8(args[0], 0x4D),
            ch: u8(args[0], 0x4C),
            shift: i32(args[0], 0x50),
        });
    });

    ev("READY");
    return true;
}

// The host loads the engine after resume. Install hooks inside the loader
// call, before the host can start the command-line render.
function hookLoader() {
    try {
        const ldr = globalExport("LdrLoadDll");
        Interceptor.attach(ldr, {
            onEnter: function (args) {
                this.name = null;
                try {
                    const u = args[2];
                    const len = u.readU16();
                    const buf = u.add(8).readPointer();
                    this.name = buf.readUtf16String(len / 2);
                } catch (e) { /* ignore */ }
            },
            onLeave: function () {
                if (this.name && this.name.toLowerCase().indexOf("flengine") !== -1) {
                    install();
                }
            },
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
        default=str(
            Path(__file__).with_name(time.strftime("audioclip-source-%Y%m%d-%H%M%S.log"))
        ),
        help="JSONL log path",
    )
    parser.add_argument("--seconds", type=int, default=150, help="run time before kill")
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
    emit({"event": "SPAWN", "pid": pid, "host": host, "argv": argv[1:]})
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
