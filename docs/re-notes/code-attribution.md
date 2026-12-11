# Code attribution — mapping RVAs to Delphi owners

Status: **complete for the readable image.** Every VMT slot target is a real
function start, and the new tool names its owning class, slot index and unit.

## 1. Problem

Three anchors were tested in `00-triage.md` section 9. String literals only
cover library text, FL's own form strings are DFM data with no code reference,
and the `.idata` call sites are scrambled. The reliable anchor is Delphi RTTI:
a class reference points at its virtual-slot array, and each slot is a code RVA.

## 2. Tool

`tools/attribute.py` scans the 3,504 validated VMTs with the reader from
`tools/rtti_map.py`, inverts every slot pointer, and checks each target against
the exception-directory function starts.

```bash
ENGINE=/c/Users/user/RustDAW/reference/reference-engine.dll
py -3 tools/attribute.py "$ENGINE"
py -3 tools/attribute.py "$ENGINE" --rva 0x9285E0
py -3 tools/attribute.py "$ENGINE" --unit Mixer.Voices
py -3 tools/attribute.py "$ENGINE" --csv > /tmp/attribution.csv
```

`--rva` answers "which class owns this code?" and prints every owner.
`--unit` limits the scan to one subsystem. `--csv` writes one row per
(target, class, slot, unit).

## 3. Result

Report: `dumps/code-attribution.txt`.

| Measure | Value |
|---------|-------|
| Classes scanned | 3,504 |
| Virtual slot pointers | 51,931 |
| Distinct code targets | 9,981 |
| Targets inside `.text` | 9,981 (100%) |
| Targets at an exact function start | 9,981 (100%) |
| Targets shared by several classes | 2,757 |
| Classes with at least one target | 3,050 |

Every slot pointer is code, not data, and every one lands on a function start
from the exception directory. That closes the "is this a real method?" gap.
The 2,757 shared targets are inherited slots: a subclass that does not override
a virtual method points at the parent's body. A shared target therefore proves
the class is reachable, not that the class implements that slot.

Examples:

| Target | Owner | Slot | Unit |
|--------|-------|------|------|
| `0x9285E0` | `TMixVoice` | 0 | `Mixer.Voices` |
| `0xE52EA0` | `TFruityInstanceA` | 0 | `FL_Instance` |
| `0xE53530` | `TFruityInstanceW` | 0 | `FL_Instance` |
| `0x27D070` | no VMT slot | — | `DSP_Resample` function, called by six factories |

`0x27D070` is a constructor helper, not a virtual method, so no VMT points at
it. That is a valid negative result: attribution only covers virtual slots, not
every function.

The scan also corrected the engine-instance class names. The actual RTTI names
are `TFruityInstanceA` (class ref `0xE52A38`) and `TFruityInstanceW` (class ref
`0xE52BF8`), both in unit `FL_Instance`, with parents `TFruityComInstance` and
`TFruityComInstanceW`. Earlier notes used `TEngineInstanceA`/`W`; every note and
the README now use the names read from the binary.

## 4. Limits

1. Only virtual slots are attributed. A plain function, a constructor helper or
   an import thunk has no owner unless a caller is known.
2. Inheritance makes a target ambiguous. `--rva` lists all owners, and the
   largest groups are the `TObject` defaults: `0xC820` has 2,330 owners.
3. The name is the Delphi class name, not a source method name. The published
   method table is still not decoded (`02-rtti-vmt.md` section 5), so the slot
   index is the method identity.
4. The `.wd1`/`.wd3` obfuscated functions have no VMT slots; they stay outside
   this map.

## 5. Reproduction

```bash
ENGINE=/c/Users/user/RustDAW/reference/reference-engine.dll
py -3 tools/attribute.py "$ENGINE" > docs/re-notes/dumps/code-attribution.txt
py -3 tools/attribute.py "$ENGINE" --rva 0x9285E0
```

Expected: `0x9285E0` is a function start with one owner, `TMixVoice` slot 0,
unit `Mixer.Voices`; the summary reports 9,981 distinct targets, all exact
function starts, and 2,757 shared targets.
