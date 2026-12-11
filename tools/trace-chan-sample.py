"""Trace TChanWAVSample at runtime under the reference host.

Checks:
  0x5CE5C0  constructor return: live VMT, class name, record 1, +0x490 tail
  0x5CE860  class slot: tail check at the logged 0x5CE860 call
  0xBE4570  channel init: `[channel+0x330]` identity and tail
  0x928D30  AudioClip slot 0: `[voice+0x260]` channel and `[channel+0x330]`
  0x928810  Hybrid slot 0: same channel/sample path
  0x5CE230  source-record copy into the voice (cap 30)
  0x5CDE60  record finalizer (cap 120)

Run the offline render with:

    MSYS2_ARG_CONV_EXCL='*' rtk py -3 tools/trace-chan-sample.py --seconds 12 \
        --host-arg /R --host-arg /Ewav --host-arg '/F<folder with one project>'

Writes JSON lines to tools/chan-sample-<timestamp>.log.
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
    ev("ENGINE", { base: engine.base.toString() });
    function rva(x) { return engine.base.add(x); }
    function u8(p, off) { try { return p.add(off).readU8(); } catch (e) { return null; } }
    function u32(p, off) { try { return p.add(off).readU32(); } catch (e) { return null; } }
    function i32(p, off) { try { return p.add(off).readS32(); } catch (e) { return null; } }
    function u64(p, off) { try { return p.add(off).readU64().toString(); } catch (e) { return null; } }
    function f32(p, off) { try { return p.add(off).readFloat(); } catch (e) { return null; } }
    function ptr(p, off) { try { return p.add(off).readPointer(); } catch (e) { return null; } }
    function ptrOrNull(p, off) {
        try {
            const v = p.add(off).readPointer();
            return v.isNull() ? null : v;
        } catch (e) { return null; }
    }
    function bytes(p, off, n) {
        try {
            const b = p.add(off).readByteArray(n);
            return b === null ? null : Array.from(new Uint8Array(b), x => x.toString(16).padStart(2, "0")).join("");
        } catch (e) { return null; }
    }
    function className(vmt) {
        try {
            const p = vmt.sub(0x88).readPointer();
            const n = p.readU8();
            if (n < 1 || n > 64) return null;
            return p.add(1).readUtf8String(n);
        } catch (e) { return null; }
    }
    function describe(p) {
        if (p === null || p.isNull()) return null;
        let vmt = null;
        try { vmt = p.readPointer(); } catch (e) { return { obj: p.toString(), vmt: null }; }
        if (vmt.isNull()) return { obj: p.toString(), vmt: null };
        return {
            obj: p.toString(),
            vmt: vmt.toString(),
            vmt_rva: "0x" + vmt.sub(engine.base).toString(16),
            class: className(vmt),
        };
    }
    function rec(p) {
        if (p === null || p.isNull()) return null;
        return {
            base: p.toString(),
            d00: u32(p, 0x00), d04: u32(p, 0x04),
            d08: i32(p, 0x08), d0c: i32(p, 0x0c), d10: i32(p, 0x10),
            d14: i32(p, 0x14), d18: i32(p, 0x18), d1c: i32(p, 0x1c),
            d20: i32(p, 0x20), d24: i32(p, 0x24), d28: i32(p, 0x28),
            d2c: i32(p, 0x2c), d30: i32(p, 0x30), d34: i32(p, 0x34),
            p38: [i32(p, 0x38), i32(p, 0x3c), i32(p, 0x40)],
            f44: f32(p, 0x44), f48: f32(p, 0x48), f4c: f32(p, 0x4c),
            f50: f32(p, 0x50), f54: f32(p, 0x54),
            d58: i32(p, 0x58), d5c: i32(p, 0x5c), d60: i32(p, 0x60),
            d64: i32(p, 0x64), f70: f32(p, 0x70), f74: f32(p, 0x74),
            d78: i32(p, 0x78),
        };
    }
    function records(obj) {
        const out = [];
        for (let i = 0; i < 5; i++) out.push(rec(obj.add(0x170 + i * 0xA0)));
        return out;
    }
    function tail(obj) {
        return {
            qword: u64(obj, 0x490),
            hex: bytes(obj, 0x490, 8),
            beyond: bytes(obj, 0x498, 8),
        };
    }
    function slot() {
        return u64(engine.base.add(0x5CE488), 0);
    }
    function voiceStates(voice) {
        const out = [];
        for (let i = 0; i < 5; i++) {
            const p = voice.add(0xA8 + i * 0x24);
            out.push({
                base: p.toString(),
                d00: u32(p, 0x00), d04: u32(p, 0x04), d08: i32(p, 0x08),
                d0c: i32(p, 0x0C), d10: f32(p, 0x10), d14: f32(p, 0x14),
                d18: i32(p, 0x18), d1c: i32(p, 0x1C), d20: i32(p, 0x20),
            });
        }
        return out;
    }
    function sampleSummary(voice) {
        const channel = ptrOrNull(voice, 0x260);
        const sample = channel === null ? null : ptrOrNull(channel, 0x330);
        const copy = ptrOrNull(voice, 0x0C);
        return {
            voice: voice.toString(),
            channel: channel === null ? null : channel.toString(),
            sample: describe(sample),
            voice_0c: describe(copy),
            slot_5CE488: slot(),
            records: sample === null ? null : records(sample),
            tail: sample === null ? null : tail(sample),
            voice_states: voiceStates(voice),
        };
    }

    const counts = {};
    function capped(name, limit) {
        const max = limit || 40;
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

    hook(0x5CE5C0, "chan_ctor", function (args) {
        this.logged = capped("chan_ctor", 30);
        if (this.logged) this.obj = args[0];
    }, function (ret) {
        if (!this.logged) return;
        const obj = ret.isNull() ? this.obj : ret;
        ev("CHAN_CTOR", Object.assign(describe(obj), {
            records: records(obj),
            tail: tail(obj),
        }));
    });

    hook(0x5CDE60, "rec_final", function (args) {
        this.logged = capped("rec_final", 120);
        if (!this.logged) return;
        this.rec = args[0];
        ev("REC_FINAL", { rec: args[0].toString(), before: rec(args[0]) });
    }, function () {
        if (!this.logged) return;
        ev("REC_FINAL_RET", { rec: this.rec.toString(), after: rec(this.rec) });
    });

    hook(0x5CE230, "rec_copy", function (args) {
        if (!capped("rec_copy", 30)) return;
        ev("REC_COPY", {
            dest: args[0].toString(),
            src: args[1].toString(),
            src_fields: rec(args[1]),
            dest_before: rec(args[0]),
        });
    });

    hook(0x928D30, "ac_ctor", function (args) {
        this.logged = capped("ac_ctor", 80);
        if (!this.logged) return;
        this.voice = args[0];
        ev("AC_CTOR", sampleSummary(args[0]));
    }, function () {
        if (this.logged) ev("AC_CTOR_RET", { voice: this.voice.toString(), voice_states: voiceStates(this.voice) });
    });

    hook(0x928810, "hy_ctor", function (args) {
        if (!capped("hy_ctor", 40)) return;
        ev("HY_CTOR", sampleSummary(args[0]));
    });

    hook(0x5CE860, "chan_free", function (args) {
        if (!capped("chan_free", 30)) return;
        ev("CHAN_FREE", Object.assign(describe(args[0]), { tail: tail(args[0]) }));
    });

    hook(0xBE4570, "chan_init", function (args) {
        this.logged = capped("chan_init", 30);
        if (this.logged) this.channel = args[0];
    }, function () {
        if (!this.logged) return;
        const p = ptrOrNull(this.channel, 0x330);
        ev("CHAN_INIT", {
            channel: this.channel.toString(),
            sample: describe(p),
            tail: p === null ? null : tail(p),
        });
    });

    ev("READY");
    return true;
}

function hookLoader() {
    try {
        const ldr = globalExport("LdrLoadDll");
        Interceptor.attach(ldr, { onLeave: function () { install(); } });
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
    const timer = setInterval(function () { if (install()) clearInterval(timer); }, 100);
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
        default=str(Path(__file__).with_name(time.strftime("chan-sample-%Y%m%d-%H%M%S.log"))),
        help="JSONL log path",
    )
    parser.add_argument("--seconds", type=int, default=12, help="run time before kill")
    parser.add_argument("--host-arg", action="append", default=[], help="host argument; repeat")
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
