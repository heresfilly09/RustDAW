# Code review graph

Last updated: 2026-12-11.

This is the living review map for RustDAW. It links the host, the engine
instance, the voice path and the Rust crates. The notes and dumps stay the
source of truth; this page is the index and the review queue.

## How to read it

- **Green** — confirmed by disassembly or a runtime trace.
- **Amber** — candidate name or role; the bytes show the behaviour, not the name.
- **Red** — open or unproven.
- **Grey** — empty Rust scaffold or no evidence yet.

An edge without a label is a structural link. A labelled edge gives the call,
offset or value that proves it.

## 1. Host and engine instance

```mermaid
flowchart LR
  host["reference-host.exe<br/>host shell"]
  export["reference-engine.dll<br/>CreateEngineInstance"]
  a["TFruityInstanceA<br/>facade, 20 slots"]
  w["TFruityInstanceW<br/>implementation, 20 slots"]
  teardown["W slot 0 teardown<br/>0xDC2790 finalizer"]
  unload["FreeLibrary<br/>host exits 0"]

  host -->|"0x6F37<br/>CreateEngineInstance(0xC0, 0xEDE95A, host, &inst)"| export
  export -->|"returns A"| a
  a -->|"slots 1-15, 18-19 forward"| w
  a -->|"slot 0"| teardown
  host -->|"0x77B9<br/>A slot 0"| a
  host -->|"FreeLibrary<br/>after slot 0"| unload

  classDef confirmed fill:#d4edda,stroke:#2e7d32,color:#000
  class host,export,a,w,teardown,unload confirmed
```

Runtime evidence: create blocked for 11.1 s in total, returned 0 after
`WM_CLOSE`, then A slot 0 ran for 1.089 s. One Frida run. The JSONL log records
create and slot 0; the window state came from PowerShell.

## 2. Voice path

```mermaid
flowchart LR
  base["TMixVoice<br/>17 slots"]
  hybrid["TMixVoiceHybrid"]
  gen["TMixVoiceGenPlug"]
  audio["TMixVoiceAudioClip"]
  auto["TMixVoiceAutomationClip"]
  slot0["base slot 0<br/>0x9285E0"]
  kind["+0x22C kind candidate<br/>GenPlug 1; AutomationClip -1; Hybrid/AudioClip do not write it"]
  bind["0x927100<br/>bind/register candidate"]
  handle["+0x14 bind handle"]
  entry["+0x2A8 selected entry<br/>table 0x12B1098"]
  rec["+0x2B0 record<br/>0x5774F0"]
  envelopes["5 voice send-envelope states<br/>+0xA8 + i*0x24"]
  chan["+0x260 channel<br/>TChannel family"]
  sample["+0x0C TChanWAVSample<br/>class ref 0x5CE550, 0x498 bytes<br/>5 x 0xA0 envelopes at +0x170"]
  buf["+0x2E8<br/>TResampler instance<br/>class ref 0x278980, 352 bytes"]
  cfg["0x27D360<br/>buffer config"]
  slot15h["Hybrid slot 15<br/>0x928700"]
  slot15a["AudioClip slot 15<br/>0x928C00"]
  inst["new Hybrid/AudioClip instance<br/>0x10320 -> 0xF960 / 0xFB40"]
  builder["0x27D070<br/>TResampler constructor"]
  clsinit["class-ref wrapper group (candidate)<br/>0x92BDE0 / 0x92BD80"]
  prep["0x27D440<br/>buffer prepare (candidate)"]
  alloc["+0x108 buffer<br/>0x27D270 allocation"]
  shift["+0x48 frame shift<br/>table[format]+channels-1<br/>loaded 2ch format 1 -> 3 (confirmed)<br/>empty 2 (confirmed 4.8.1)"]
  aux["+0xF8 auxiliary object<br/>0x277F60 (candidate)"]
  fmt["+0xF0 copy callback table 0xFE6F08<br/>24 slots confirmed"]
  render["AudioClip slot 13<br/>0x926B90 render bridge<br/>role candidate"]
  bufmix["0x27EB90<br/>render dispatch/copy<br/>two-pass staging confirmed"]
  s16["0x27DFE0<br/>word-access copy<br/>read 0x27E07A / copy write 0x27E07F"]
  s32["0x27E1F0<br/>dword-access copy<br/>empty/default 2; read 0x27E288 / copy write 0x27E28C"]
  s64["0x27E3F0<br/>qword-access copy<br/>loaded 2ch format 1, runtime-proven 4.8.2; read 0x27E48C / copy write 0x27E490"]
  slots["base slots 4-16<br/>6 ret, two 0.0, two 0, clear, mode, setup/cleanup"]

  base --> hybrid
  base --> gen
  base --> audio
  base --> auto
  hybrid --> slot0
  gen --> slot0
  audio -->|"0x17934B2 gate"| slot0
  auto -->|"0x1793386 gate"| slot0
  base --> slots
  gen --> kind
  hybrid --> bind
  gen --> bind
  bind --> handle
  hybrid --> entry
  entry --> rec
  hybrid --> envelopes
  chan -->|"0x9248AB / +0x330"| sample
  sample -->|"0x5CE230 x5"| envelopes
  hybrid --> slot15h
  audio --> slot15a
  clsinit -->|"class ref"| slot15h
  clsinit -->|"class ref"| slot15a
  slot15h -->|"0x10320 allocates"| inst
  slot15a -->|"0x10320 allocates"| inst
  inst -->|"0x92873F / 0x928C3F store"| buf
  slot15h -->|"0x27D070([0x2788B8], 1)"| builder
  slot15a -->|"0x27D070([0x2788B8], 1)"| builder
  builder -->|"returns object"| buf
  buf --> cfg
  buf -->|"0x27D440"| prep
  prep -->|"0x27D360"| cfg
  cfg -->|"0x27D270"| alloc
  cfg -->|"qword table"| fmt
  prep -->|"0x27D47D writes [buf+0x48]"| shift
  shift -->|"0x27EB90 reads it"| bufmix
  prep -->|"0x27D4F0 / 0x27D4C0"| aux
  audio -->|"slot 13 = 0x926B90"| render
  render -->|"0x926C26 rcx=[self+0x2E8]"| bufmix
  bufmix -->|"0x27EE55 / 0x27EEBE vtable+0x20 before dispatch"| aux
  bufmix -->|"[buf+0x48] == 1; 0x27F893"| s16
  bufmix -->|"[buf+0x48] == 2 (empty/default); 0x27F8A2"| s32
  bufmix -->|"[buf+0x48] == 3 (loaded 32-bit stereo); 0x27F8B1"| s64
  bufmix -->|"0x27F8FC call [buf+0xF0]"| fmt
  render -->|"0x926E0D [buf+0xF8]; 0x926E27 vtable+0x18"| aux

  classDef confirmed fill:#d4edda,stroke:#2e7d32,color:#000
  classDef candidate fill:#fff3cd,stroke:#b26a00,color:#000
  classDef open fill:#f8d7da,stroke:#c62828,color:#000
  class base,hybrid,gen,audio,auto,slot0,entry,rec,envelopes,sample,slots,slot15h,slot15a,inst,alloc,s16,s32,s64 confirmed
  class bind,handle,chan,buf,cfg,builder,clsinit,kind,prep,shift,aux,fmt,render,bufmix candidate
```

The five send-level envelopes are the strongest link to the mixer: the
`TChanWAVSample` at `+0x0C` owns five 0xA0-byte envelope records at
`+0x170+i*0xA0`, and 0x5CE230 copies each into the voice at `+0xA8+i*0x24`.
Record 1 is the active/default envelope; the runtime trace saw its voice state
at `(2, 1.0, 1.0)` and the other four at `(1, 0, 0)` in all 45 voices. The
`+0x490` tail is zero at construction, init and destruction; no reader or
writer was found. The render path
is now proven through the first sample copy: AudioClip slot 13 passes the
`+0x2E8` buffer to 0x27EB90, which dispatches on `[buffer+0x48]` to
0x27DFE0/0x27E1F0/0x27E3F0. The API names and the `+0xF0`/`+0xF8` roles remain
candidate.

Slot 15 first receives a class ref from the wrapper. 0x928700/0x928C00 call
0x10320; 0x10320 calls VMT `-0x30` (0xF960), which allocates the class size,
and 0xFB40 installs the class ref and zeroes the object. 0x928728 then replaces
`self` with the new voice instance. The stores at 0x92873F/0x928C3F therefore
write the instance field `+0x2E8`, not class memory. The class-ref call is
proven; the object role is candidate.

0x27D360 is buffer setup, not render. It calls 0x27D270, which allocates and
maintains the `+0x108` buffer, and selects a `+0xF0` table entry. 0x27D440
prepares the buffer and creates or releases the `+0xF8` auxiliary object
through 0x277F60; the create branch needs `+0x78`, and the release branch needs
`+0xF8`. The sample copy lies past this boundary, but `+0xF8` is used on both sides:
0x27EB90 calls its vtable `+0x20` before dispatch at 0x27EE55/0x27EEBE, and
AudioClip slot 13 calls vtable `+0x18` after the copy at 0x926E27. 0x27EB90
calls `[buffer+0xF0]` at 0x27F8FC. The roles of both pointers are still
candidate.

The loaded sample path derives `+0x48` as 3 for stereo. 0x87CAA0 sets format
1 on the new sample object at 0x87CB5B/0x87CB95, and 0x294AD0 allocates 4-byte
samples and keeps format 1 at 0x294E8E/0x294FB8. 0x27D440 then writes
`[buffer+0x48]` at 0x27D47D, so the first body is 0x27E3F0 (runtime-proven in
4.8.2). The empty/default path 0x291EC0 uses 2 channels and format 0, giving 2;
the 4.8.1 trace read `+0x48 = 2` for a 2-channel format-0 source. Dispatch
then selects 0x27E1F0, but no trace hooked that body, so the selection stays
candidate. AudioClip passes `[self+0x0C]` to 0x27DDA0; a runtime trace proved this is
the sample object (05 section 4.8.1), and the static class is `TChanWAVSample`
(05 section 4.5.2); no live class ref was read. The object's base init is
0x290030 inside 0x5CE5C0.

## 3. Rust target

```mermaid
flowchart LR
  app["rustdaw-app<br/>CLI shell"]
  engine["rustdaw-engine<br/>device + graph + PDC"]
  mixer["rustdaw-mixer<br/>voices + strip + buses"]
  seq["rustdaw-sequencer<br/>MIDI + patterns"]
  playlist["rustdaw-playlist<br/>arrangement"]
  record["rustdaw-record<br/>monitor + takes"]
  inst["rustdaw-instruments<br/>4 generators"]
  fx["rustdaw-effects<br/>9 effects"]
  project["rustdaw-project<br/>transport + export"]
  plugins["rustdaw-plugins<br/>VST3 + CLAP"]
  ui["rustdaw-ui<br/>not started"]

  app --> engine
  app --> project
  app -.->|"planned"| ui
  engine --> mixer
  engine --> seq
  engine --> inst
  engine --> fx
  mixer --> fx
  seq --> playlist
  seq --> inst
  playlist --> project
  record --> project
  project --> engine
  plugins --> engine

  classDef done fill:#d4edda,stroke:#2e7d32,color:#000
  classDef grey fill:#e9ecef,stroke:#6c757d,color:#000
  class app,engine,mixer,seq,playlist,record,inst,fx,project,plugins done
  class ui grey
```

## 4. Review ledger

| Node or edge | Status | Evidence |
|--------------|--------|----------|
| Host call at `0x6F37`; slot 0 at `0x77B9` | confirmed | `03-host-shell.md` |
| Create returns after the window closes | confirmed, one run | `dumps/lifetime-trace-frida.jsonl` |
| A/W 20-slot split; slot 0 teardown | confirmed | `04-engine-instance.md` |
| W slots 1-19 API names | open | five slots 6, 7, 14, 16, 17 are unprovable |
| Six voice classes and 17-slot tables | confirmed | `05-mixer-voices.md`, `dumps/rtti-classes.txt` |
| Base slots 4-16 | confirmed | `dumps/mixvoice-base-and-init.disasm.txt` |
| Hybrid/GenPlug constructor order | confirmed | same dump |
| `0x927100` bind/register | candidate | call order and `+0x14` success test |
| `+0x0C` sample object | confirmed (static and runtime) | 0x9248AB sets it to `[[+0x260]+0x330]`; 0xBE4570 creates that object with class ref 0x5CE550 = `TChanWAVSample` (0x498 bytes, unit `Instruments`); 0x5CE5C0 fills five 0xA0 records at `+0x170`; 05 section 4.5.2 |
| `TChanWAVSample` live class ref | confirmed (runtime) | 45 AudioClip ctors over 8 samples: `[channel+0x330]` = `[voice+0x0C]`; VMT RVA 0x5CE550; class name `TChanWAVSample`; `[0x5CE488]` = the same VMT. `tools/trace-chan-sample.py`; 05 section 4.5.2.1 |
| `TChanWAVSample` five envelopes | confirmed shape; working name; targets open | Five 0xA0 records at `+0x170..+0x48F` are send-level envelopes; 0x5CDE60 computes four stage coefficients and three points; 0x5CE230 copies each into a 0x24 voice state. Record `i` maps to voice send slot `i` (working name); record 1 is active `(2, 1.0)` and records 0/2/3/4 are idle `(1, 0.0)` in all 45 traced voices. 05 section 4.5.2.2 |
| `+0x490` tail | candidate: alignment padding | Zero in all 45 ctors and in the first 30 logged channel inits/calls (cap 30); no sample-code access found; five records end at 0x490 and the instance is 0x498 bytes. 05 section 4.5.2.3 |
| `+0x22C` voice kind | candidate | GenPlug sets 1; AutomationClip sets -1; Hybrid/AudioClip do not write it |
| Slot 15 factory allocation | confirmed | classref -> 0x10320 -> VMT -0x30 (0xF960) -> 0x9410/0xFB40; 0x928728 replaces self |
| `+0x2E8` store | instance write confirmed; object is `TResampler` | 0x92873F / 0x928C3F store the 0x27D070 result; the class ref 0x278980 comes from slot 0x2788B8 |
| `0x27D070` TResampler constructor | confirmed | class ref slot 0x2788B8 -> 0x278980; 352 bytes, unit `DSP_Resample`; writes `+0x18`/`+0x20`/`+0x28`/`+0x30`, `+0xB0`, `+0xE0`, `+0x100`; six callers, all load 0x2788B8 |
| `TResampler` +0x18..+0x30 | confirmed (static) | The four doubles cache the last stretch call. 0x27DAE0 is their only reader found in the class; it compares `xmm2` to `+0x28`, `+0x18` to `+0x20` and `xmm3` to `+0x30`, calls `[+0xF8]` vtable +8, then stores `+0x20 = +0x18`, `+0x28 = xmm2`, `+0x30 = xmm3`. Its single direct caller is 0x9278D0. The constructor seeds 1.0/-1.0/-1.0/0.5; 0x27DDA0 resets `+0x18`/`+0x20`/`+0x28` on a source change. `05-mixer-voices.md` 4.5.3 |
| `0x27D360` buffer setup | confirmed | 0x27D270 allocates `+0x108`; 0x27D360 sets `+0xE8`/`+0xF0`; read bodies have no sample access |
| `+0xF8` auxiliary object | candidate | created by 0x277F60 when `+0x78` is non-null; vtable +0x20 before dispatch, +0x18 after the copy |
| `+0xF8` ordering | confirmed | 0x27EE55/0x27EEBE call +0x20 before 0x27F880 dispatch; 0x926E27 calls +0x18 after 0x27EB90 returns |
| `+0xF0` table entry | confirmed | table 0xFE6F08, selected by mode and channel bytes; called at 0x27F61D/0x27F6DC (0x27EB90) and 0x27F8FC/0x27F98F (0x27F790) |
| AudioClip slot 13 -> 0x27EB90 | confirmed call path; slot role candidate | 0x926C26 passes `[self+0x2E8]`, output pointer and global count |
| `0x27EB90` format dispatch | confirmed | 0x27F880: `[buffer+0x48]` 1/2/other -> 0x27DFE0/0x27E1F0/0x27E3F0; the staging block and cache fill are in 0x27EF03-0x27F768 |
| `+0xF0` callback selection | confirmed | 0x27D360: mode buckets 1/2/3, allocation mode capped at 0x200, index `bucket*4 + channels*2 + plane` with channels 1 or 2, shared table 0xFE6F08 (second base 0xFE6F68) |
| `+0xF0` table entries | confirmed | 24/24 reachable slots are `.pdata` function starts in `.text`; buckets 1-2 never read `+0xE4`, bucket 3 does; the last slots q16/q17 at 0xFE6F88/0xFE6F90 overlap the second table's q4/q5 |
| `+0xF8` stretch object | creation confirmed; vtable outside the image | 0x27D4F0 gates on `+0x78`, 0x277F60 returns a licensed time-stretch SDK object; +0x18/+0x20 are SDK methods |
| Copy loop window | confirmed | 0x27DDA0 writes `+0x60`/`+0x68` as qwords from the source loop points (0x27DE90/0x27DEB8) and `+0x74` at 0x27DDBB; `+0x70` is the wrap counter; 0x27D200 derives the cached range |
| Two-pass staging fill | confirmed | `+0xE4 == mode` at 0x27D281; pivot `+0x110` at 0x27D333; both passes cover `mode` frames and fill `2*mode` elements; cache refill at 0x27F53E-0x27F5DC |
| Bucket-3 table contract | confirmed | All eight bucket-3 callbacks read `[+0x140]` and `[+0x148]` once; frame `k` pairs a stride-8 fraction with a stride-8 pointer from index 0 of each chunk. Pass 1 (fractions) writes four doubles per frame; pass 2 (pointers) reads them and writes one `f32` per frame per channel: 4 bytes mono, 8 bytes stereo. `+0x150` is `count4*0x40` scratch in two `count*0x20` halves. The second-table group uses a different window formula and one more call level. `05-mixer-voices.md` 4.10.1, `dumps/mixvoice-callback-tables.disasm.txt` |
| Bucket-3 helper targets | confirmed (runtime) | Both slots relocate to writable cells 0x11EA830/0x11EAC60; after load the cells hold `dsp_ippv2_x64.dll` exports `ippsSin_64f_A50` (ordinal 369, +0x1056310) and `ippsThreshold_LT_64f_I` (ordinal 425, +0xC22A10). A 12 s render logged 2,332 calls to each, all returning to 0x27A49D/0x27A459 in the 2-channel plane-1 callback 0x27A330. `05-mixer-voices.md` 4.10.2, `dumps/mixvoice-bucket3-helpers-trace.txt` |
| First audio-sample access | confirmed | source reads word 0x27E07A, dword 0x27E288, qword 0x27E48C; source-data writes 0x27E07F/0x27E28C/0x27E490; silence writes 0x27E05B/0x27E2AF/0x27E46B |
| Copy fill direction | confirmed | `[buffer+0x40]` source; `+0x110` pivot; pass 1 writes backwards from it, pass 2 forwards from `+0x110 + 1`; the two passes fill `[+0x108, +0x108 + 2*mode)` |
| `+0x48` loaded stereo | confirmed (runtime) | 0x87CAA0 sets format 1 at 0x87CB95; 0x294AD0 allocates 4-byte samples and sets format 1 at 0x294FB8; 0x27D47D stores 3. Command-line render trace: a 2-channel format-1 AudioClip source; 0x27DDA0 wrote `+0x48 = 3` and 0x27EB90 read 3. `05-mixer-voices.md` 4.8.2, `dumps/mixvoice-format1-trace.txt` |
| First loaded copy body | confirmed (runtime) | `+0x48 == 3` -> 0x27E3F0; read 0x27E48C, write 0x27E490. The qword body ran 200 times on the 2-channel format-1 render (the hook cap). `05-mixer-voices.md` 4.8.2, `dumps/mixvoice-format1-trace.txt` |
| `+0x48` empty/default | confirmed (runtime) | 0x291EC0 calls 0x2903C0 with 2 channels, format 0; 0x27D47D stores 2. The 4.8.1 trace read 2 on buffer 0xB011180 after the 0x27DDA0 chain, for a 2-channel format-0 source. `05-mixer-voices.md` 4.8.1 |
| First empty/default body | candidate | `+0x48 == 2` -> 0x27E1F0; read 0x27E288, write 0x27E28C. The 4.8.1 trace did not hook 0x27E1F0, so the selection is static-only. `05-mixer-voices.md` 4.8.1, `dumps/mixvoice-render-samples.disasm.txt` |
| AudioClip source identity | confirmed (runtime) | 0x92908C reads `[self+0x0C]`; trace: it equals the 0x290030 sample object and the 0x27DDA0 source argument, with +0x4C/+0x4D set by 0x2903C0. 0x87CAA0 had no hits on this path |
| Audio sample copy path | confirmed | Range clamp, out-of-range zero pad and two passes. Pass 2 is 0x27E10F/0x27E318/0x27E51D: source `edx+1..edx+mode` to `+0x110+1..+0x110+mode`. The `+0x70` catch-up is a loop wrap, not a step. A non-looping source stops at 0x27F4B6 or cuts at 0x27F4C7 and clamps at 0x27F743. The 2-channel format-1 render ran 0x27E3F0 (4.8.2). `05-mixer-voices.md` 4.9, `dumps/mixvoice-render-samples.disasm.txt`, `dumps/mixvoice-copy-window.disasm.txt` |
| Borer workspace MCP | server verified; client reload pending | `.agents/mcp.json` alias `borer-workspace`; direct initialize/load_binary/binary_info |
| Rust mixer model | layout, records, copy selection, the format-1 copy trace, callback selection, the bucket-3 table contract, the two-pass staging fill, the loop wrap, the cached range, the tail branch, the `TResampler` class record, the `TChanWAVSample` send-envelope decode, the typed voice state and the buffer geometry | `crates/rustdaw-mixer`: 116 tests |
| Rust channel strip | inserts, balance pan, fader, mute/solo gating, checked ranges | `channel.rs`; tests include a lane render |
| Rust sends and returns | five slots, pre/post fader, aux gain and mute | `sends.rs`; tests include the five-send limit |
| Rust routing matrix | explicit input-to-output connections, signed gain, sum at output | `matrix.rs`; tests cover split, sum and disconnect |
| Rust master and meters | sum, output gain, limiter; peak, RMS, peak hold, K-weighted LUFS | `master.rs`, `meter.rs`; limiter latency 96 samples |
| Code attribution | 51,931 slot pointers -> 9,981 targets, all exact function starts; 2,757 shared | `tools/attribute.py`, `dumps/code-attribution.txt`, `code-attribution.md` |
| Subsystem notes | 20/20 covered | `00-triage.md` section 6.1 |
| Rust crates | 10 crates with code; `rustdaw-dsp` and `rustdaw-ui` are empty scaffolds | `crates/*/src/lib.rs` |

## 5. Next review queue

1. Name the target bus or parameter of each of the five `TChanWAVSample` send-level envelopes. The record shape and record 1 state are resolved; the `+0x490` tail is an alignment-padding candidate. No target names were found in the image.
2. Read the role of `TMixVoice404` (class ref `0x9212F0`, 688 bytes, 17 slots). Its class record and slot map are known; no caller names it yet.
3. Decode the PDC delay storage and the latency-compensation chain walk. The string evidence is complete; no delay field is read.
4. Leave W slots 6, 7, 14, 16 and 17 alone unless a subsystem needs them.
5. The UI remains out of scope. The scope/editor DSP and the form layout are not read.

## 6. How to update this graph

1. Add a node when a new function, class, field or crate appears.
2. Add an edge only when the note or dump shows the call, offset or value.
3. Use `confirmed`, `candidate` or `open`; never promote a name on a guess.
4. Link the note or dump in the ledger.
5. Update **Last updated** and add a changelog row.

## 7. Tooling note

The REA skill was read; no REA MCP server was used. Borer is registered under
the workspace alias `borer-workspace` in `.agents/mcp.json`. The home
`~/.agents/mcp.json` already has `borer`; the workspace alias avoids the later
home override. A direct MCP handshake from the workspace entry returned `borer`
0.2.12, `load_binary` read the engine as PE x86-64, and `binary_info` returned
the same module facts. The Freebuff CLI reads the project `.agents/mcp.json`;
Freebuff Desktop reads the home `~/.agents/mcp.json`, which already has `borer`.
The client must reload MCP servers before the tools appear; this chat did not
reload. `borer 0.2.12` also reads the module from the CLI. It does not discover
`0x928810` as a function start; its nearest lookup is
`sub_9281e0`. The voice bodies therefore still come from `tools/disasm_at.py`
and `tools/xref.py`. Borer `fieldrefs 0x2E8` returns 485 sites but none in
0x928700/0x928C00; it has no discovered function covering either address. The
raw `tools/disp_refs.py` scan is what found the two slot 15 stores. A Borer call graph from
`CreateEngineInstance` is available with:

```bash
C:/Users/user/AppData/Local/Programs/borer/borer.exe \
  callgraph reference/reference-engine.dll 0xF729D0 callees
```

The output is unnamed `sub_*` nodes, so it is not the review graph above.

## Changelog

| Date | Change |
|------|--------|
| 2026-12-10 | Initial graph: host, engine instance, voice classes, base slots 4-16, Hybrid/GenPlug, bind helper, Rust scaffold, review queue. |
| 2026-12-10 | Added the `borer-workspace` MCP entry and its direct handshake result. |
| 2026-12-10 | Added the slot 15 `+0x2E8` writers and 0x27D070 initializer. |
| 2026-12-10 | Proved slot 15 allocates a new voice instance before the store, and traced 0x27D360 to buffer setup without a render entry. |
| 2026-12-10 | Added the AudioClip slot 13 -> 0x27EB90 render bridge, the three sample-copy bodies and the exact first sample reads/writes. |
| 2026-12-10 | Corrected the `+0xF8` order: vtable +0x20 runs before sample dispatch, +0x18 after the copy; relabelled `+0x110` as a backward write ceiling. |
| 2026-12-10 | Traced the loaded sample path: 0x87CAA0/0x294AD0 keep format 1, so stereo `+0x48` is 3 and the candidate actual first body is 0x27E3F0; empty/default 2 selects 0x27E1F0. |
| 2026-12-10 | Matched the README badges to the crate: layout, records and copy selection done; voice state and buffer geometry in progress. `MixVoice::route` now keeps all 0x30 bytes. |
| 2026-12-10 | Decoded the per-frame copy body: backwards walk, range clamp to the first or last valid frame, zero pad only outside the range and the `[+0xE4]` frame count. Added `FrameCopy::pick`, `copy_frame` and `Buffer::copy_frame`. |
| 2026-12-10 | Decoded the `+0xF0` bucket/index selection and the `+0xF8` stretch gate. Found that `+0xF8` is a licensed time-stretch SDK object, so its vtable bodies are outside the image. |
| 2026-12-10 | Verified every `+0xF0` slot against the exception directory: 24/24 reachable slots are function starts, and the two table bases share one qword block. |
| 2026-12-10 | Runtime trace proved the AudioClip source identity: `[self+0x0C]` is the 0x290030 sample object and the 0x27DDA0 source argument; 0x27D360 read `+0xF0 = 0x2799F0` for mode 12. |
| 2026-12-10 | Decoded the 0x27EB90 staging, the second copy pass and the loop wrap. Corrected `+0x60`/`+0x68` to the loop window and `+0x74` to the loop flag; the model now fills the `2*mode` block. |
| 2026-12-10 | Decoded the bucket-3 `+0xF0` table reads: one stride-8 fraction and one stride-8 pointer per frame from index 0, split over two passes, with `count4*0x40` scratch. Corrected the 0x27F8FC call to the separate function 0x27F790 and added the table contract to the model. |
| 2026-12-10 | Identified the `+0x2E8` object as a `TResampler` (class ref 0x278980, 352 bytes, unit `DSP_Resample`, parent `TElastiqueResampleSourceInputProvider`). 0x27D070 is its constructor; all six callers load `[0x2788B8]`. Added the class record and constructor defaults to the model. |
| 2026-12-10 | Followed `+0x0C` to `[[+0x260]+0x330]` and identified the object as `TChanWAVSample` (class ref 0x5CE550, 0x498 bytes, unit `Instruments`, parent `TWAVSample`). 0xBE4570 creates it; 0x5CE5C0 fills five 0xA0-byte send sources at `+0x170`, which 0x5CE230 copies into the voice. Added the class record and send-source view to the model. |
| 2026-12-10 | Ran a command-line render of a project with a 2-channel format-1 AudioClip source: 0x2903C0 set 2/1, 0x27DDA0 wrote `+0x48 = 3`, 0x27EB90 returned to 0x926C2B and 0x27E3F0 ran 200 times (the hook cap). Promoted the loaded shift and first loaded body to confirmed; added the trace dump and the 79th test. |
| 2026-12-10 | Promoted the empty/default `+0x48` shift to confirmed (runtime): the 4.8.1 trace read 2 for a 2-channel format-0 source. The 0x27E1F0 body stays candidate because no trace hooked it. |
| 2026-12-10 | Traced the two bucket-3 helper slots: both are IPP exports from `dsp_ippv2_x64.dll`, `ippsSin_64f_A50` (ordinal 369) and `ippsThreshold_LT_64f_I` (ordinal 425). A 12 s render logged 2,332 calls to each, all returning to 0x27A330's call sites. Closed the helper-body queue item. |
| 2026-12-10 | Read the live class ref at `[channel+0x330]`: 45 AudioClip ctors, 8 samples, VMT RVA 0x5CE550, class `TChanWAVSample`, `[0x5CE488]` equal to the same VMT. Named the five `+0x170` records send-level envelopes: 0x5CDE60 computes four stage coefficients and three points, record 1 is active `(2, 1.0)` and the other four idle `(1, 0.0)` in all 45 voices. The `+0x490` tail is zero at ctor/init/0x5CE860 with no reader or writer: alignment padding candidate. |
| 2026-12-10 | Named the four `TResampler` constructor doubles: 0x27DAE0 caches the last stretch call in `+0x18`/`+0x20`/`+0x28`/`+0x30`, its single direct caller is 0x9278D0, and 0x27DDA0 resets the cache on a source change. Added note section 4.5.3 and the cache dump. |
| 2026-12-11 | Closed the mixer in Rust: voice state, buffer geometry, sample-copy stereo test, channel strip, five sends/aux returns, routing matrix, master bus/limiter and peak/RMS/LUFS metering. 114 mixer tests. |
| 2026-12-11 | Added `tools/attribute.py`: 51,931 slot pointers, 9,981 distinct targets, all exact function starts. Corrected the engine classes to `TFruityInstanceA`/`W` in every note and the README. |
| 2026-12-11 | Added the nine missing subsystem notes: 20/20 coverage with class sizes, slots, strings and evidence limits. `00-triage.md` section 6.1 is the index. |
