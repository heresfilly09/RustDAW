# Decompiler — Borer plus a bounded fallback

Status: **complete for the readable `.text` surface.** Borer 0.2.12 is the
interactive decompiler. `tools/pseudo.py` is the fallback for functions Borer
does not discover, and it uses the x64 exception directory for exact bounds.

## 1. Why a fallback exists

Borer's function list is a discovery result, not the PE function table. It
misses `0x928810`, the `TMixVoiceHybrid` slot 0 body, even though the exception
directory has a 501-byte function there. `tools/disasm_at.py` can disassemble
from that RVA, but it has no exact end and no block structure.

`tools/pseudo.py` reads `Pe.function_table()`, finds the containing function,
stops at its end, labels branch targets and prints calls with the `.pdata` gate
resolved. It is a control-flow sketch, not a source decompiler.

## 2. Usage

```bash
ENGINE=/c/Users/user/RustDAW/reference/reference-engine.dll
py -3 tools/pseudo.py "$ENGINE" --rva 0x928810
py -3 tools/pseudo.py "$ENGINE" --rva 0x928810 --owners
py -3 tools/attribute.py "$ENGINE" --rva 0x928810
```

`--owners` adds the VMT owner (class, slot, unit). The owner scan costs one
full RTTI pass; without it the tool is one function decode.

## 3. What the sketch shows

Report: `dumps/pseudo-928810.txt` (116 lines).

```text
; function 0x928810
; owner TMixVoiceHybrid slot 0 [Mixer.Voices]
; size 501 bytes
func_928810:
  ...
  call sub_17933f7 -> 0x9285e0 (.text)
  call sub_17933fe -> 0x927100 (.text)
  test al, al
  if je goto L_9289fb
  ...
  call sub_1793405 -> 0x5774f0 (.text)
```

The sketch confirms the call order already in `05-mixer-voices.md`: the Hybrid
constructor calls the base slot 0 at `0x9285E0`, then the bind/register
candidate at `0x927100`. It also shows the table write to `+0x2A8`, the route
record call to `0x5774F0` with `rdx = self + 0x2B0`, the channel byte check at
`+0x2D7`, and the copy of the selected entry's `+0x38` into buffer `+0x100`
when the channel byte is at least 2.

## 4. Limits

1. No type recovery. Locals are register and stack expressions, not variables.
2. No expression folding. Arithmetic stays as separate instructions.
3. Indirect calls stay `call ... (indirect)`; the target register is not
   tracked.
4. The sketch stops at the function-table end. A tail jump to another function
   is shown as an outside target, not followed.
5. The `.wd1`/`.wd3` obfuscated functions are not decoded by Borer, the sketch
   or `disasm_at.py`. Their pages are only readable after decryption at load.
6. The published-method table encoding is still open; virtual slots remain the
   method identity.

## 5. Reproduce

```bash
ENGINE=/c/Users/user/RustDAW/reference/reference-engine.dll
py -3 tools/pseudo.py "$ENGINE" --rva 0x928810 --owners > docs/re-notes/dumps/pseudo-928810.txt
py -3 tools/xref.py "$ENGINE" info 0x928810
```

Expected: `info` reports function `0x928810`, size 501, six callees; the sketch
reports the `TMixVoiceHybrid` slot-0 owner and the two constructor calls above.
