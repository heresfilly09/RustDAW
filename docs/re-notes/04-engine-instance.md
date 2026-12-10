# Engine instance — `TFruityInstanceA`

Scope: the object returned by `CreateFruityInstance`, its class, and its 20-slot
interface. Addresses are RVAs in `FLEngine_x64.dll` (preferred base 0x400000).

## 1. Result

The returned object is `TFruityInstanceA` (unit `FL_Instance`, parent
`TFruityComInstance` in `FL_DLLOpen`): 32 bytes, 20 virtual slots. The engine also
builds a `TFruityInstanceW` twin, but the export returns the A variant. The names
suggest ANSI/wide, but no code proves the encoding.

The host calls slot 0 only. Slot 0 is the run entry: it clears the engine's
instance slot, calls slot 0 of the application object at rva 0x11C60F0, then
destroys the wrapper. It returns when the application call returns; the host
then unloads the DLL. Most of the other 19 slots forward to the application
object; the host never calls them.

## 2. Class table

| Class | Class ref (slot table) | Unit | Parent | Size | Slots |
|-------|------------------------|------|--------|------|-------|
| `TFruityInstanceA` | 0xE52A38 | `FL_Instance` | `TFruityComInstance` (0x582FA8, `FL_DLLOpen`) | 32 | 20 |
| `TFruityInstanceW` | 0xE52BF8 | `FL_Instance` | `TFruityComInstanceW` (0x583178, `FL_DLLOpen`) | 32 | 20 |

The class refs come from the class map in `dumps/rtti-classes.txt` (lines
1715-1716 and 3369). The parent classes are 32 bytes with 20 slots; all 20
parent entries point at 0xC820, a shared default implementation (not a stub).
The children override all 20.

`class_ref` is the first virtual-slot entry. The 20 qwords at 0xE52A38 are the
method pointers; slot 0 is 0x1252EA0 (rva 0xE52EA0). The VMT header is at
negative offsets from the class ref (`-0x20` is `TObject.Destroy` at 0xFA70,
`-0x80` is the 32-byte instance size).

## 3. Where the instance is built

The unit initialization at 0xdad280 builds both objects:

```
0xdad280  mov rcx, [0xE52B30]        ; W slot table pointer -> 0x1252BF8
0xdad287  mov dl, 1
0xdad289  call 0xE53470              ; W constructor
0xdad28e  mov rcx, [0x11D9F28]       ; W output slot -> 0x15EB228
0xdad295  mov [rcx], rax

0xdad298  mov rcx, [0xE52970]        ; A slot table pointer -> 0x1252A38
0xdad29f  mov dl, 1
0xdad2a1  call 0xE52DE0              ; A constructor
0xdad2a6  mov rcx, [0x11D9F30]       ; A output slot -> 0x15C60E8
0xdad2ad  mov [rcx], rax
```

- The class refs are **preferred-base VAs** stored in `.text`: 0x1252A38 at
  0xE52970 and 0x1252BF8 at 0xE52B30. Subtract 0x400000 for the RVA.
- The output globals are pointers to slots: `[0x11D9F30]` = 0x15C60E8 (A slot),
  `[0x11D9F28]` = 0x15EB228 (W slot). The A slot is zero in the file; the W slot
  is in a section with no raw data at that rva.
- The constructors are 0xE52DE0 (A) and 0xE53470 (W), both called with the class
  ref in `rcx` and `dl=1`. The A constructor writes a 16-byte 0x00..0x0F block at
  +8; the field meaning is unknown.
- The export returns `[[0x11D9F30]]`:

```
0x00F73591  mov rcx, [0x11D9F30]     ; -> 0x15C60E8
0x00F73598  mov rcx, [rcx]           ; -> TFruityInstanceA object
0x00F7359B  mov [arg4], rcx          ; *instance_out
```

Dumps: `dumps/instance-init.disasm.txt`.

## 4. Slot 0 — run and self-free

`TFruityInstanceA` slot 0 is 0xE52EA0:

```
0xE52EA9  mov qword [0x11C60E8], 0   ; clear the A instance slot
0xE52EB4  cmp qword [0x11C60F0], 0   ; application object present?
0xE52EBC  je 0xE52ED1
0xE52EBE  mov rcx, [0x11C60F0]
0xE52EC5  mov rax, [0x11C60F0]
0xE52ECC  mov rsi, [rax]             ; application VMT
0xE52ECF  call [rsi]                 ; application slot 0
0xE52ED1  mov rcx, rbx               ; this
0xE52ED4  mov dl, 1
0xE52ED6  mov rbx, [rbx]             ; instance VMT
0xE52ED9  call [rbx - 0x20]          ; TObject.Destroy
```

Three things follow:

1. The run is **one-shot**. It clears the same global slot the export reads
   (0x11C60E8), so the engine singleton is nil while the application runs.
2. The real work is the call through 0x11C60F0. That is a separate object, the
   engine's application object. The wrapper is not the application.
3. The wrapper **destroys itself** before returning. The host's pointer is dead
   after slot 0 returns; the host frees the descriptor and calls `FreeLibrary`
   next.

`TFruityInstanceW` slot 0 (0xE53530) is not the same path. It clears
`0x11C60F0`, checks `0x11C60E8`, conditionally calls that instance's slot 0,
calls 0xDC2790, destroys itself, and tail-jumps to 0xDC2790. It looks like a
shutdown path, not a second run entry. The export never returns W.

Dump: `dumps/instance-slots.disasm.txt`, slot 0.

## 5. The 20-slot map

Most methods read the application object at 0x11C60F0 and call the entry at the
listed VMT offset. The wrapper holds no engine state of its own.

| Slot | A code | Target | Shape |
|------|--------|--------|-------|
| 0 | 0xE52EA0 | app slot 0, then Destroy | run + self-free |
| 1 | 0xE52EF0 | app +0x08 | forward |
| 2 | 0xE52F10 | app +0x10 | forward |
| 3 | 0xE52F30 | app +0x18 | forward; result normalized to 0/1 |
| 4 | 0xE52F60 | `[[[0x11DC110]]+0x10]` object, +0x40 | argument conversion |
| 5 | 0xE530C0 | app +0x28 | forward |
| 6 | 0xE530E0 | app +0x30 | argument conversion |
| 7 | 0xE53270 | app +0x38 | forward |
| 8 | 0xE531A0 | app +0x40 | argument conversion |
| 9 | 0xE53290 | app +0x48 | forward |
| 10 | 0xE532B0 | app +0x50 | forward |
| 11 | 0xE532D0 | app +0x58 | forward |
| 12 | 0xE532F0 | app +0x60 | forward |
| 13 | 0xE53310 | app +0x68 | forward |
| 14 | 0xE53330 | app +0x70 | forward |
| 15 | 0xE53360 | app +0x78 | forward |
| 16 | 0xE53380 | — | helper call with a global |
| 17 | 0xE533A0 | — | helper call with a global |
| 18 | 0xE53000 | app +0x90 | argument conversion |
| 19 | 0xE533C0 | app +0x98 | argument conversion |

Notes on the map:

- Slot 4 does **not** use the application pointer. It loads `[0x11DC110]`
  (0x141A520), reads `[0x141A520]` to get object B, takes `[B+0x10]`, and calls
  `[+0x40]` on that object. The target is a different global object, not the
  0x11C60F0 application.
- Slot 8 does use the application pointer and calls its +0x40. Slot 8 is the
  application method with that offset; slot 4 is a different method target.
- Slots 6, 18 and 19 call string/argument helpers before the application call.
  The exact argument types are not read.
- Slots 16 and 17 call a helper with a global and do not use the 0x11C60F0
  pointer in their first 24 instructions.
- The application object is called at 17 distinct offsets from 0x00 to 0x98;
  its VMT therefore has at least 20 slots (0-19), though only 17 are observed.
  Its class is not yet known. Slot 0 is its run/loop entry; the rest are the
  engine API the wrapper exposes.

The direct forward pattern is visible at slot 1:

```
0xE52EF4  mov rcx, [0x11C60F0]
0xE52EFB  mov rax, [0x11C60F0]
0xE52F02  mov rax, [rax]
0xE52F05  call [rax + 8]
0xE52F08  ret
```

## 6. Host contract

`FL64.exe` uses only this much of the object:

1. `CreateFruityInstance(0xC0, 0xEDE95A, host, &instance)` returns 0 or 1 (the
   host also accepts 2, not seen in the export) and writes the
   `TFruityInstanceA` pointer.
2. `instance->vtable[0]()` with `rcx = instance`.
3. On return, free the host descriptor and `FreeLibrary(engine)`.

The host never calls slots 1-19 and never touches the object again. The engine
owns the UI and the lifetime; slot 0 is the whole session. This matches the host
reading in `03-host-shell.md` §6.

## 7. What this means for RustDAW

- Model two objects, not one. The instance adaptor is small, has a 20-slot VMT,
  and owns the run lifetime. The application object is the long-lived engine
  with the real application API (at least 20 entries). The adaptor can be
  thrown away; the application object is the DAW.
- The run is consuming: after slot 0 returns, the instance is freed. In Rust,
  `Engine::run(self)` (or a `run` that consumes the handle) matches the observed
  contract better than a reusable `start`/`stop` pair.
- The host contract needs no slot beyond 0. The 20-slot interface is the
  engine's internal surface, not something `FL64.exe` exercises. RustDAW can
  start with a single `run` entry and grow the API behind it.
- The A/W split is unresolved. The W slot 0 is a cleanup path, so do not model
  W as a wide twin yet; the A variant is the one the host uses.

## 8. Open questions

1. The class of the application object at 0x11C60F0. It has a VMT with at least
   20 slots, but it is zero in the file and the only direct RIP-relative write
   in `.text` is the W slot 0 clearing it. The writer is indirect or in the
   obfuscated regions.
2. Whether A/W is an ANSI/wide split or two different lifetimes. W slot 0 is a
   cleanup path, not a second run entry; what 0xDC2790 is remains open.
3. The semantics of slots 1-19. The target offsets are known; argument and
   return meanings are not.
4. What the global object at 0x11DC110 is, why slot 4 calls
   `[[[0x11DC110]]+0x10]` at +0x40, and what the conversion helpers at
   0x1834110, 0x183415A, 0x1834125 and 0x18341DA do.
5. Whether the application object can be null in a normal run. The code skips
   the run and destroys the wrapper if it is; the export's init should set it.

## 9. Reproduction

```bash
ENGINE=/c/Users/user/RustDAW/reference/FLEngine_x64.dll
py -3 tools/rtti_map.py "$ENGINE" --class TFruityInstanceA
py -3 tools/disasm_at.py "$ENGINE" --rva 0xE52EA0 --count 30
py -3 tools/disasm_at.py "$ENGINE" --rva 0xE53530 --count 30
py -3 tools/disasm_at.py "$ENGINE" --rva 0xDAD280 --count 30
```

Dumps:

| File | Content |
|------|---------|
| `dumps/instance-init.disasm.txt` | unit init: W and A constructors, global slots |
| `dumps/instance-slots.disasm.txt` | all 20 `TFruityInstanceA` slots |
