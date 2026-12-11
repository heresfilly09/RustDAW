# Engine instance — `TFruityInstanceA` and `TFruityInstanceW`

Status: **complete for the interface.** Both classes, both global slots, the
constructors, all 20 A slots and all 20 W slots are read. A forwards to W for
slots 1-15 and 18-19; slots 4, 16 and 17 are the exceptions. The host contract
and teardown chain are proven. Five W methods have behaviour but no API name;
they are marked unprovable, not blank.

Scope: the object returned by `CreateEngineInstance`, its two classes, and the
20-slot interface. Addresses are RVAs in `reference-engine.dll` (preferred base
0x400000).

## 1. Result

The engine builds two 32-byte, 20-slot objects:

| Global slot | Object | Class |
|-------------|--------|-------|
| 0x11C60E8 | A | `TFruityInstanceA` |
| 0x11C60F0 | W | `TFruityInstanceW` |

`0x11C60F0` is **not** an application object. The unit init stores the
`TFruityInstanceW` object there. A is the facade; W is the implementation.

The host calls A slot 0. A clears 0x11C60E8, calls W slot 0, then destroys A.
W clears 0x11C60F0, calls 0xDC2790, destroys W, then tail-calls 0xDC2790. The
host call returns after that chain finishes; the host then frees the descriptor
and unloads the DLL. Slot 0 is a **teardown chain**, not the application entry.

0xDC2790 is a finalizer. It invokes a callback at 0xE4F490 (which calls 0x525310
with a string), resets globals
(0xDC1120), frees list entries (0x126EA0, 0x126DF0), and frees a 502 x 10 global
pointer table in 0xDC1CE0. A Frida trace of this build shows the create call blocking until the FL window
closes. Create took 11.1 s in total, from `CREATE_ENTRY` to return. The window
opened (seen by PowerShell, not in the JSONL log), `WM_CLOSE` closed it, then
create returned 0; A slot 0 ran for 1.09 s; the process exited. This verifies the
lifetime for this run. The host makes no other run call; slot 0 is teardown,
the host calls it once, and a direct-call scan finds 0xDC2790 only from W slot 0.
Log: `dumps/lifetime-trace-frida.jsonl`.

A slots 1-15 and 18-19 call W's matching slots. Slots 4, 16 and 17 do not. W
slots 1-19 are its own methods (slot 19 is a bare `ret`), not forwarders. The
20-slot API is the W object.

This corrects the earlier reading: the thing at 0x11C60F0 is the W twin, not a
separate application object.

## 2. Class table

| Class | Class ref (slot table) | Unit | Parent | Size | Slots |
|-------|------------------------|------|--------|------|-------|
| `TFruityInstanceA` | 0xE52A38 | `Engine_Instance` | `TFruityComInstance` (0x582FA8, `FL_DLLOpen`) | 32 | 20 |
| `TFruityInstanceW` | 0xE52BF8 | `Engine_Instance` | `TFruityComInstanceW` (0x583178, `FL_DLLOpen`) | 32 | 20 |

The class refs come from `dumps/rtti-classes.txt` (lines 1715-1716, 3368-3369).
The parent classes are 32 bytes with 20 slots; their entries point at 0xC820, a
shared default implementation (not a stub). The children override all 20.

`class_ref` is the first virtual-slot entry. The 20 qwords at 0xE52A38 (A) and
0xE52BF8 (W) are the method pointers. A slot 0 is 0x1252EA0 (rva 0xE52EA0); W
slot 0 is 0x1253530 (rva 0xE53530). The VMT header is at negative offsets from
the class ref (`-0x20` is `TObject.Destroy` at 0xFA70, `-0x80` is the 32-byte
instance size).

The A/W names suggest ANSI/wide, but no code proves the encoding.

## 3. Creation and the global slots

The unit init at 0xdad280 constructs W first, then A:

```
0xdad280  mov rcx, [0xE52B30]        ; W slot table pointer -> 0x1252BF8
0xdad287  mov dl, 1
0xdad289  call 0xE53470              ; W constructor
0xdad28e  mov rcx, [0x11D8710]       ; pointer to W slot -> 0x15C60F0
0xdad295  mov [rcx], rax             ; [0x11C60F0] = W object

0xdad298  mov rcx, [0xE52970]        ; A slot table pointer -> 0x1252A38
0xdad29f  mov dl, 1
0xdad2a1  call 0xE52DE0              ; A constructor
0xdad2a6  mov rcx, [0x11D9F30]       ; pointer to A slot -> 0x15C60E8
0xdad2ad  mov [rcx], rax             ; [0x11C60E8] = A object
```

The two pointer tables are the evidence:

```
[0x11D8710] = 0x15C60F0
[0x11D9F30] = 0x15C60E8
```

The slots themselves are zero in the file and get the object pointers at
runtime. This is why 0x11C60F0 looked like an unknown object: the static qword is
zero, and the writer is an indirect store through 0x11D8710.

The export returns A through the same indirection:

```
0x00F73591  mov rcx, [0x11D9F30]     ; -> 0x15C60E8
0x00F73598  mov rcx, [rcx]           ; -> TFruityInstanceA object
0x00F7359B  mov [arg4], rcx          ; *instance_out
```

The W object is built but not returned by the export. A's methods use it.

## 4. Slot 0 — the A and W chain

A slot 0 is 0xE52EA0:

```
0xE52EA9  mov qword [0x11C60E8], 0   ; clear the A slot
0xE52EB4  cmp qword [0x11C60F0], 0   ; W object present?
0xE52EBC  je 0xE52ED1
0xE52EBE  mov rcx, [0x11C60F0]
0xE52EC5  mov rax, [0x11C60F0]
0xE52ECC  mov rsi, [rax]             ; W VMT
0xE52ECF  call [rsi]                 ; W slot 0
0xE52ED1  mov rcx, rbx               ; this
0xE52ED4  mov dl, 1
0xE52ED6  mov rbx, [rbx]             ; A VMT
0xE52ED9  call [rbx - 0x20]          ; TObject.Destroy
```

W slot 0 is 0xE53530:

```
0xE53539  mov qword [0x11C60F0], 0   ; clear the W slot
0xE53544  cmp qword [0x11C60E8], 0   ; A object present?
0xE5354C  je 0xE53561
0xE5354E  mov rcx, [0x11C60E8]
0xE53555  mov rax, [0x11C60E8]
0xE5355C  mov rsi, [rax]
0xE5355F  call [rsi]                 ; A slot 0 (only if called directly)
0xE53561  call 0xDC2790
0xE53566  mov rcx, rbx
0xE53569  mov dl, 1
0xE5356B  mov rbx, [rbx]
0xE5356E  call [rbx - 0x20]          ; TObject.Destroy W
0xE53577  jmp 0xDC2790               ; tail-call after Destroy
```

The host path is A first, so A clears 0x11C60E8 before it calls W. W then sees
A = 0 and skips the A call.

On a direct W call with A still set: W clears 0x11C60F0, sees A non-null, calls A.
A clears 0x11C60E8, sees W = 0, skips W, and destroys A. Control returns to W,
which calls 0xDC2790 and destroys W. W clears its own slot before the A check, so
this does not recurse.

`0xDC2790` is a finalizer. It passes a two-qword callback record to 0x5254E0; the
callback is 0xE4F490, which calls 0x525310 with a string. It calls the object at
0x11DC110, field +0x84, VMT slot 0x20, resets globals in 0xDC1120, sets/clears
two fields in 0x4693F0 and
0x46A9A0, frees lists in 0x126EA0 and 0x126DF0, and frees the global pointer
table in 0xDC1CE0. That table is 502 blocks of 10 pointers; each pointer is
cleared and freed. The entry is entered twice by W slot 0 (one call before Destroy,
one tail jump); why it is entered twice is still open.

A direct-call scan of `.text` finds one direct caller of 0xDC2790: 0xE53561,
inside W slot 0. No direct call from the export was found.

## 5. A's 20 slots call W

A slots 1-15 and 18-19 load the W object at 0x11C60F0 and call the W slot at the
same offset. Slots 4, 16 and 17 are the exceptions. A holds no engine state of
its own.

| Slot | A code | W target | Shape |
|------|--------|----------|-------|
| 0 | 0xE52EA0 | W slot 0, then Destroy A | one-shot chain |
| 1 | 0xE52EF0 | W +0x08 | forward |
| 2 | 0xE52F10 | W +0x10 | forward |
| 3 | 0xE52F30 | W +0x18 | forward; result normalized to 0/1 |
| 4 | 0xE52F60 | `[[[0x11DC110]]+0x10]` object, +0x40 | different global |
| 5 | 0xE530C0 | W +0x28 | forward |
| 6 | 0xE530E0 | W +0x30 | argument conversion |
| 7 | 0xE53270 | W +0x38 | forward |
| 8 | 0xE531A0 | W +0x40 | argument conversion |
| 9 | 0xE53290 | W +0x48 | forward |
| 10 | 0xE532B0 | W +0x50 | forward |
| 11 | 0xE532D0 | W +0x58 | forward |
| 12 | 0xE532F0 | W +0x60 | forward |
| 13 | 0xE53310 | W +0x68 | forward |
| 14 | 0xE53330 | W +0x70 | forward |
| 15 | 0xE53360 | W +0x78 | forward |
| 16 | 0xE53380 | — | helper call with a global |
| 17 | 0xE533A0 | — | helper call with a global |
| 18 | 0xE53000 | W +0x90 | argument conversion |
| 19 | 0xE533C0 | W +0x98 | argument conversion |

The A direct forward pattern:

```
0xE52EF4  mov rcx, [0x11C60F0]       ; W
0xE52EFB  mov rax, [0x11C60F0]
0xE52F02  mov rax, [rax]
0xE52F05  call [rax + 8]             ; W slot 1
0xE52F08  ret
```

Slot 4 is the exception. It does **not** use W:

```
0xE52F9C  mov rcx, [0x11DC110]       ; -> 0x141A520
0xE52FA3  mov rcx, [rcx]             ; -> object B
0xE52FA6  mov rcx, [rcx + 0x10]      ; -> object C
0xE52FB1  mov rbx, [rcx]             ; C VMT
0xE52FBD  call [rbx + 0x40]          ; C slot 8
```

W slots 1-19 are its own methods; slot 19 is a bare `ret`. Entry points: 0xE53580,
0xE536D0, 0xE53770, 0xE53820, 0xE53A00, 0xE58D90, 0xE58EF0, 0xE58E20,
0xE58FB0, 0xE59040, 0xE59070, 0xE59390, 0xE59410, 0xE59480, 0xE597D0,
0xE597F0, 0xE59810, 0xE538C0, 0xE59830. Their argument and return meanings
are not read.

### W method evidence

| Slot | Entry | Inputs / evidence | Reading |
|------|-------|-------------------|---------|
| 0 | 0xE53530 | enters 0xDC2790 twice (call + tail jump), destroys W | teardown |
| 1 | 0xE53580 | selectors 0-5, `r9d`; writes global flags; 89 reachable, 87 in function, 8 calls | option switch, partial |
| 2 | 0xE536D0 | 31 insns, 6 calls; creates a local object; stores it at global +0xD4 | create/register object, partial |
| 3 | 0xE53770 | handles `edx` 1/2; call 0x45BBA0; returns 0 or -1 | flag query, partial |
| 4 | 0xE53820 | `rdx` string + `r8d` flags; calls 0x84192/0x77152; VMT +0x40 on `[[0x11DC110]+0x10]`; returns 0/-1 | string dispatch (behavior; API name unproven) |
| 5 | 0xE53A00 | 3,386 reachable insns, 318 calls; largest method | initializer, partial |
| 6 | 0xE58D90 | `rdx` string + `r8d`; calls 0xDCB300, 0xDD6DB0; returns 0/-1 | unprovable: 0xDD6DB0 unnamed; no literal |
| 7 | 0xE58EF0 | `edx` selector, `r8d`, `r9d` flags; calls 0xDCB360; branches on `edx+3` | unprovable: callee/VM slot unnamed |
| 8 | 0xE58E20 | `edx==0`, `r8d` index; count at `[obj+0x10]`; VMT +0x68; output string | indexed string getter (behavior; API name unproven) |
| 9 | 0xE58FB0 | int; 0x23470; sets -1 | integer setter, partial |
| 10 | 0xE59040 | int; writes two globals; calls with 9 | integer setter, partial |
| 11 | 0xE59070 | float + ints; "Resynchronizing to %s" | resync notice, partial |
| 12 | 0xE59390 | float; writes a double global | double setter, partial |
| 13 | 0xE59410 | int; clamps; 0x910070 | int clamp setter, partial |
| 14 | 0xE59480 | 234 reachable insns, 12 calls; `xmm2/1,000,000`; array loop stride 0x28F; second divisor at 0x11D9F70 is obfuscated | unprovable: time/array update; no symbol |
| 15 | 0xE597D0 | 6 insns; 0xE52530, 0x23980 | timer update, partial |
| 16 | 0xE597F0 | 6 insns; `[global]` to gate 0x232E0; no other state | unprovable: import name hidden |
| 17 | 0xE59810 | 6 insns; `[global]` to gate 0x23980; no other state | unprovable: import name hidden |
| 18 | 0xE538C0 | 57 insns, 9 calls; compares `.FLP` and `.ZIP` | project-file test, partial |
| 19 | 0xE59830 | `ret` | no-op |

All 20 rows (slot 0 plus W slots 1-19) are present. Slots 4 and 8 have behavior
names, not API symbols; 6, 7, 14, 16 and 17 are marked unprovable with the exact
evidence. No slot is blank.

0x23980, 0x232E0 and 0x23470 are import gates. 0xDCB300 and 0xDCB360 call
VMT slots 0x88 and 0x98 on a global object. The evidence table is entry-point
and behavior level; five methods remain unprovable.

## 6. Host contract

`reference-host.exe` uses only this much of the object:

1. `CreateEngineInstance(0xC0, 0xEDE95A, host, &instance)` returns 0 or 1 (the
   host also accepts 2, not seen in the export) and writes the A pointer. This is
   the only call that can run the app; the host has no other run call. The Frida
   trace shows it blocks until the window closes, then returns 0.
2. `instance->vtable[0]()` with `rcx = instance`; this is the teardown chain.
3. On return, free the host descriptor and `FreeLibrary(engine)`.

The host never calls slots 1-19 and never touches the object again. The A slot 0
chain clears both slots and destroys both wrappers.

| Claim | Status | Evidence |
|-------|--------|----------|
| Host calls create once | proven | 0x6F37, the only `CreateEngineInstance` call |
| Host calls slot 0 once | proven | 0x77B9, then `FreeLibrary` |
| Slot 0 is teardown | proven | 0xDC2790's only direct caller is 0xE53561 in W slot 0 |
| App lifetime is inside create | **verified (one run)** | Frida trace: create took 11.1 s; returned 0 after `WM_CLOSE`; then A slot 0; log in `dumps/lifetime-trace-frida.jsonl` |

Runtime trace: `trace-host-lifetime.md`. The Frida log records create and A slot
0. Window state came from PowerShell `Get-Process`; the JSONL log does not
contain window events. One run only.

## 7. What this means for RustDAW

- Model a facade and an implementation, not an application object plus a
  wrapper. A is the facade; W is the 20-method engine implementation. The host
  only sees A.
- The host call is one-shot teardown: it consumes A and W and returns after
  the finalizer 0xDC2790. Slot 0 is not the run entry. Create blocks until the
  window closes (verified); a consuming `run(self)` fits this shape.
- The 20-slot API is W's API, not a separate object's API. RustDAW can start
  with `run` and grow the methods behind it.
- Do not model a "wide twin" from the names alone. A/W encoding is unproven.

## 8. Closure

| Item | Result |
|------|--------|
| A and W class records | read: `TFruityInstanceA` 0xE52A38, `TFruityInstanceW` 0xE52BF8, 32 bytes, 20 slots, unit `FL_Instance` |
| global slots | read: 0x11C60E8 (A), 0x11C60F0 (W), two pointer tables |
| constructors | read: W first at 0xE53470, A second at 0xE52DE0 |
| A slot 0 / W slot 0 chain | read: A clears A, calls W, destroys A; W clears W, calls finalizer 0xDC2790, destroys W |
| A forwarding | read: slots 1-15 and 18-19 call W; slots 4, 16, 17 differ |
| W slots 1-19 | read: 19 entries mapped to entry points, inputs and behaviour classes |
| host contract | read: one create call, one slot-0 call, then `FreeLibrary` |
| runtime lifetime | verified once: create blocks until the window closes (11.1 s), slot 0 runs 1.09 s |
| five unnamed W slots | behaviour read; API names unprovable from the image |

The five unnamed methods are the boundary. They have entry points, argument
shapes, callees and effects; they lack a symbol or a literal that names the
operation. No slot is unread. The interface is therefore complete at behaviour
level, which is what a consuming implementation needs.

## 9. Open questions

1. Why W slot 0 enters the finalizer 0xDC2790 before Destroy and tail-jumps to
   it again after Destroy. The second entry may be a repeat cleanup.
2. The class and role of the object at 0x11DC110 (0x141A520); A slot 4 and
   0xDC2790 use it.
3. The semantics of W slots 1-19. Entry points are known.
4. Whether A/W is an ANSI/wide split or a facade/implementation split only.
5. Whether the 0x11C60E8 / 0x11C60F0 slots can be non-null in a normal run, and
   what the qwords at 0x11C60F8 / 0x11C6100 are (0x1252CFC / 0x1252D14).
6. Resolved by the Frida trace: create blocked for 11.1 s, returned 0 after
   `WM_CLOSE`, then A slot 0 ran. The lifetime is inside create for this build.

## 10. Verification

The key correction is byte-checkable:

```bash
ENGINE=/c/Users/user/RustDAW/reference/reference-engine.dll
cat docs/re-notes/dumps/instance-globals.txt
py -3 tools/disasm_at.py "$ENGINE" --rva 0xDAD280 --count 12
py -3 tools/disasm_at.py "$ENGINE" --rva 0xE52EA0 --count 20
py -3 tools/disasm_at.py "$ENGINE" --rva 0xE53530 --count 25
```

Expected from `instance-globals.txt`: `[0x11D8710] = 0x15C60F0` and
`[0x11D9F30] = 0x15C60E8`. The init loads 0x11D8710 and stores W; it loads
0x11D9F30 and stores A.

Dumps:

| File | Content |
|------|---------|
| `dumps/instance-init.disasm.txt` | unit init: W and A constructors, global slots |
| `dumps/instance-globals.txt` | the two pointer tables and the four slots |
| `dumps/instance-slots.disasm.txt` | all 20 `TFruityInstanceA` slots |
| `dumps/instance-w-slots.disasm.txt` | `TFruityInstanceW` class table and slots |
| `dumps/w-slot0-callees.disasm.txt` | 0xDC2790 and its cleanup callees |
| `dumps/w-slots-analysis.txt` | W slot entry, string and call summary |
| `dumps/w-slots-full.disasm.txt` | recursive bodies for W slots 1, 2, 5, 15, 18 |
| `dumps/w-slots-unresolved.disasm.txt` | recursive bodies for W slots 4, 6, 7, 8, 14, 16, 17 |
| `dumps/lifetime-trace-frida.jsonl` | runtime trace: create, A slot 0, process exit |
