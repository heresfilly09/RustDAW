# Host shell — `reference-host.exe` and the engine contract

Status: **complete for the launcher surface.** Startup, the Media Foundation gate, the
host descriptor, engine selection and verification, the export call, the one virtual
call and the teardown are all read. The three host thunks are decoded to their exact
shape; their interface name is not in the host.

Scope: the caller side of `CreateEngineInstance`. This is the launcher that ships next to
`reference-engine.dll`; it contains the startup checks, the host descriptor, and the exact
argument values the engine receives. All addresses are RVAs from `reference-host.exe` unless stated.

Local reference copy: `C:\Users\user\RustDAW\reference\reference-host.exe`. It is not tracked by this
repository (`.gitignore` excludes `*.exe`; only `reference/reference-engine.dll` is in the tree).

## 1. Identity

| Field | Value | Evidence |
|-------|-------|----------|
| Module | `reference-host.exe` | file |
| MD5 | `c7013c00d0f37f0f1db8a43bcc1d220d` | `md5sum` |
| Size | 593,400 bytes | PE headers |
| Product | the reference DAW | `VERSIONINFO` ProductName |
| Version | 26.1.0.5530 | `VERSIONINFO` FileVersion |
| Vendor | the original vendor | `VERSIONINFO` CompanyName |
| Description | "the reference DAW" | `VERSIONINFO` FileDescription |
| Build time | 2026-07-02 14:08:55 UTC | PE timestamp `0x6a4670f7` |
| Machine | x64, PE32+ | PE headers |
| Image base | 0x140000000 | PE headers |
| Entry point | rva 0x30ed4 | PE headers |
| Exports | none | export directory |
| Imports | 6 modules, 112 symbols | import directory |
| Functions | 1,116 with unwind records, 348,503 bytes covered | exception directory |
| Sections | 7: `.text`, `.rdata`, `.data`, `.pdata`, `_RDATA`, `.rsrc`, `.reloc` | section table |

No Delphi compiler or RTTI markers appear in the triage; it is a small C/C++ launcher. It
has no UI of its own except two message boxes and one support link.

Dump: `dumps/host.triage.txt`.

## 2. Startup path

| Function | Role | Evidence |
|----------|------|----------|
| 0x30ed4 | PE entry | calls 0x31460, then jumps to 0x30d60 |
| 0x30d60 | start routine (inferred `WinMain`) | calls 0x7560 at 0x30e61; the command line arrives in `r8` |
| 0x7560 | host startup | Media Foundation check, host descriptor, call 0x62a0 |
| 0x62a0 | engine loader | selects, verifies and loads the engine; calls `CreateEngineInstance` |
| 0x5d80 | engine probe | `LoadLibraryW`, `GetProcAddress("ShowEngineChoice")`, calls it |
| 0x4b60 | engine load helper | `LoadLibraryW` on the verified path; writes the HMODULE to its second argument |

Call chain:

```
0x30ed4 entry
  -> 0x31460 (runtime initialization, inferred)
  -> 0x30d60
     -> 0x7560
        -> 0x62a0
           -> 0x5d80   probe DLL, ask for engine choice
           -> 0x4b60   load verified DLL
           -> GetProcAddress("CreateEngineInstance")
           -> CreateEngineInstance(0xC0, 0xEDE95A, host, &instance)
        -> instance->vtable[0]()
```

`0x7560` returns 0 in every path. The create call at 0x6F37 is the app lifetime;
the Frida trace confirmed it (section 6). Slot 0 at 0x77B9 is teardown.

## 3. Media Foundation gate

Before any engine work, 0x7560 checks that Windows Media Foundation is usable:

```
0x7597  LoadLibraryW("MFPlat.dll")
0x75b3  GetProcAddress(h, "MFStartup")
0x75c8  MFStartup(0x20070, 1)          ; MF_VERSION, MFSTARTUP_FULL
0x75ca  cmp eax, 0x80004001           ; E_NOTIMPL = feature not installed
0x75d6  FreeLibrary(h)
```

Any result other than `0x80004001` counts as success. On failure the host shows two
`MessageBoxA` strings (title `Media Feature Pack is missing`, text `the reference DAW requires the
Windows Media Feature Pack ...`) and, if the user presses OK, opens the the original vendor support
URL with `ShellExecuteA`.

This is a real dependency, not a version check: the reference DAW's media path needs Media
Foundation on Windows.

## 4. Host descriptor (0x38 bytes)

`0x7560` allocates 0x38 bytes at 0x75e5 (`call 0x309bc`) and fills it before calling 0x62a0:

| Offset | Value | Note |
|--------|-------|------|
| `+0x00` | rva 0x69cf0 | pointer to three host thunks (below) |
| `+0x08` | 1 (qword) | engine reads dword at +8 = 1 |
| `+0x0C` | 0 (high dword of the same qword) | engine reads dword at +0xC = 0 |
| `+0x10` | 0 | not read by the engine in this path |
| `+0x18` | rva 0x69710, `"the reference DAW"` | host product name |
| `+0x20` | rva 0x69820 (zero bytes) | empty string |
| `+0x28` | rva 0x69820 | same empty string |
| `+0x30` | rva 0x752f0 (`.data`) | 32 KB ANSI buffer; the loader writes the verified engine path here before the call |

The three thunks at 0x69cf0:

| Slot | Address | Shape |
|------|---------|-------|
| 0 | 0x7520 | sign-extends `rdx`/`r8`/`r9`, then `jmp [rcx + 0x10]`; forwards to interface slot 2 of the object in `rcx` |
| 1 | 0x7530 | `ret 0` |
| 2 | 0x7540 | selector `rdx`: 2 returns 0; 3 returns 1 when `r8 <= 1`, else 0; every other value returns 0 |

Dump: `dumps/host-thunks.disasm.txt`. The thunks are a host callback interface, not code
the host calls. Slot 0 is a forwarding wrapper around an object virtual method; slot 1 is
a no-op; slot 2 is a capability query with a version selector and a bound. The interface
name is not present in the host, and the engine's calls through the descriptor are not
statically bindable, so the shape is closed and the name stays open. What matters is that the *engine* stores this descriptor
pointer in a global (rva 0x11d7fb0) and reads the dwords at +8 and +0xC as a 1/0 tag, likely
a version or format pair (not proven). The 0x38-byte block is freed with `operator delete`
after the engine call returns.

Field +0x30 is not scratch: it aliases the 0x8000-byte `.data` buffer at rva 0x752f0 that
0x62a0 fills with the verified engine path at 0x6f05, just before calling
`CreateEngineInstance`. The copy is a narrow `strcpy_s` (0x39840 copies bytes), so the
buffer is ANSI. The descriptor is what reaches the engine; the export never reads +0x30,
so the engine's use of the path is available but unproven.

Engine side, from `dumps/export-createfruityinstance.disasm.txt`:

```
0x00f72a62  mov rax, [rip + 0x265547]       ; host descriptor global
0x00f72a69  mov rcx, [rbp + 0x630]          ; arg3
0x00f72a70  mov [rax], rcx
0x00f72a7f  mov rax, [rbp + 0x630]
0x00f72a86  mov eax, [rax + 8]              ; version major
0x00f72a9d  mov eax, [rax + 0xc]            ; version minor
```

## 5. The `CreateEngineInstance` call

At 0x6f05 the selected engine path is copied into a 0x8000-byte ANSI `.data` buffer
(rva 0x752f0), then 0x62a0 resolves the only export:

```
0x6f11  lea rdx, "CreateEngineInstance"
0x6f18  mov rcx, [rdi]                      ; HMODULE written by 0x4b60
0x6f1b  call GetProcAddress
0x6f21  test rax, rax
0x6f24  je 0x6f3c
0x6f26  mov r9, [rbp]                       ; arg2 = &instance
0x6f2a  mov r8, r14                         ; arg1 = host descriptor
0x6f2d  mov edx, 0xEDE95A
0x6f32  mov ecx, 0xC0
0x6f37  call rax
0x6f39  mov r15d, eax                       ; status
```

So the host ABI is four register arguments and no stack arguments:

```c
typedef struct HostDescriptor HostDescriptor;   /* 0x38 bytes; see section 4 */

int CreateEngineInstance(uint32_t magic_a,      /* 0x000000C0 */
                         uint32_t magic_b,      /* 0x00EDE95A */
                         const HostDescriptor *host,
                         void **instance_out);
```

The two constants are fixed. `0xC0` is not a structure size (the descriptor is 0x38);
it behaves as a format/ABI tag alongside `0xEDE95A`.

`0x62a0` returns the engine status in `r15d`; `0x7560` reads it in `ebx` at 0x76b0.

## 6. What the engine returns

`CreateEngineInstance` writes the instance pointer through its fourth argument. The write is
visible at the end of the engine export:

```
0x00f7358a  mov rax, [rbp + 0x638]          ; arg4 = &instance
0x00f73591  mov rcx, [rip + 0x266998]       ; engine global, rva 0x11d9f30
0x00f73598  mov rcx, [rcx]
0x00f7359b  mov [rax], rcx                  ; *arg4 = engine singleton
```

The value is therefore a double indirection through the engine's global slot
`0x11d9f30`. The export also returns an `int` in `eax`; the paths converge on
`[rbp+0x5dc]`, which is 0 or 1 in the code shown.

Host handling at 0x7789:

```
test ebx, 0xFFFFFFFD      ; accept 0 or 2
je   0x77b2
cmp  ebx, -2              ; 0xFFFFFFFE
jne  0x77bb
... MessageBoxA("Verification error", "The validity of the program could not be verified")
```

On an accepted status the host does exactly this:

```
0x77b2  mov rcx, [rbp - 0x21]   ; instance from CreateEngineInstance
0x77b6  mov rax, [rcx]          ; vtable
0x77b9  call [rax]              ; slot 0, no other argument registers set
```

The host calls slot 0 once and then unloads the engine. Only `rcx` is set, so the method
takes no arguments other than `this`. Slot 0 is a teardown chain, not the application
entry. The object is `TFruityInstanceA`; its slot 0 (0xE52EA0) clears the A slot at
0x11C60E8, calls slot 0 of the `TFruityInstanceW` object at 0x11C60F0 if present, then
destroys A. W calls 0xDC2790, destroys W, and tail-calls 0xDC2790. 0xDC2790 is a
finalizer: it resets globals and frees lists and a 502 x 10 pointer table.

The host has no other run call. A Frida trace shows create took 11.1 s in total,
from `CREATE_ENTRY` to its return. The window state came from PowerShell, not the
JSONL log. The order was: the window opened, `WM_CLOSE` closed it, then create
returned 0; A slot 0 ran for 1.09 s; the process exited. The lifetime is inside
create for this build, in one run. Slot 0 is teardown. After it returns, the
host calls `FreeLibrary`
on the engine HMODULE (0x77bb-0x77c4), frees the descriptor, and exits 0. See
`04-engine-instance.md`.

Status `2` is accepted but not produced by any path seen in the export; status `-2` is the
signature-verification failure.

## 7. Engine selection, verification, load

`0x62a0(host_descriptor, void **instance, HMODULE *module, std::wstring *arg4, std::wstring *arg5)`
is the loader. `arg4`/`arg5` are wide strings; the path handed to the engine is a narrow
copy. Its first job is to turn the host directory into a concrete engine path:

1. If `arg4` is empty, it copies a default string from `.data` (set up during startup).
2. It builds a candidate path, checks it with `GetFileAttributesW` (0x650a, 0x65ad).
3. It calls 0x5d80 with the base directory and the candidate name. 0x5d80:
   - checks the base directory with `GetFileAttributesW`;
   - appends `"Builds\"` (0x69b58, 7 wide characters) and builds that directory path for a
     `GetFileAttributesW` check;
   - `LoadLibraryW` on the candidate (0x5f55);
   - `GetProcAddress(..., "ShowEngineChoice")` (0x5f7e);
   - allocates a 0x8000-byte buffer, prefills it with the narrow base directory, calls
     `ShowEngineChoice` (0x5fcd), and returns the resulting string;
   - frees the probe library at 0x6140 before returning, after a successful load, on both
     success and post-load failure. Pre-load failures (0x5f3a, 0x5f42) return without
     reaching the free.
   `"Builds\"` is only used for the directory check; `ShowEngineChoice` receives the base
   directory, and the `LoadLibraryW` at 0x5f55 loads the candidate name passed in `rdx`.
4. `0x62a0` copies the returned path back into its local and verifies the file:
   - `WinVerifyTrust` at 0x685a, 0x68bd and 0x6e6a;
   - `CryptQueryObject` / `CryptMsgGetParam` / `CertFindCertificateInStore` /
     `CertGetNameStringA` / `CryptDecodeObject` / `CertCloseStore` / `CryptMsgClose`;
   - compares the certificate OID `1.3.6.1.4.1.311.2.1.12` (Windows nested signature) at
     0x6a75 and 0x6d07.
5. On success it calls the helper at 0x4b60 at 0x6ec6 with `(path, HMODULE *module)`.
   0x4b60 loads the DLL and stores the HMODULE through its second argument.
6. It copies the path into the `.data` buffer at 0x752f0 with a narrow `strcpy_s`
   (size 0x8000; the source is the `std::string` local at rbp+0x110, not the wide string)
   and calls `GetProcAddress`. This is the same buffer that the host descriptor exposes at
   +0x30 (section 4).
7. Any verification failure sets `r15d = 0xFFFFFFFE` (0x6eb1), which the host reports as
   "Verification error".

`0x5d80` also loads the candidate DLL before the signature check. That first load is the
`ShowEngineChoice` probe; the probe library is freed at 0x6140 before 0x5d80 returns, after
a successful load, on both success and post-load failure, and the selected path is loaded
again by 0x4b60. That second HMODULE is the one passed to `GetProcAddress`.

## 8. Imports and strings that define the host

Imports (6 modules, 112 symbols):

| Module | Symbols | Used for |
|--------|---------|----------|
| KERNEL32 | 98 | files, DLLs, heap, console, locale, unwind |
| USER32 | 1 | `MessageBoxA` |
| ADVAPI32 | 3 | registry read (`RegOpenKeyExW`, `RegQueryValueExW`, `RegCloseKey`) |
| SHELL32 | 1 | `ShellExecuteA` for the support link |
| WINTRUST | 1 | `WinVerifyTrust` |
| CRYPT32 | 8 | certificate and PKCS#7 inspection |

Strings:

| String | RVA | Use |
|--------|-----|-----|
| `reference-engine.dll` (UTF-16) | 0x69a68 | engine module name; copied to `.data` 0x72c10 by the static initializer at 0x1030 |
| `ShowEngineChoice` | 0x69b68 | export probed in the candidate engine |
| `CreateEngineInstance` | 0x69b98 | the only engine entry the host calls |
| `Builds\` (UTF-16) | 0x69b58 | appended to the host directory before the engine probe |
| `the reference DAW` | 0x69710 | host descriptor +0x18 |
| `Media Feature Pack is missing` | 0x69bb0 | error dialog title |
| `Verification error` | 0x69c70 | error dialog title |
| `https://support.image-line.com/redirect/kb_windows_media_feature_pack` | 0x69c38 | support link |

The static initializer at 0x1030 copies the engine name into a global `std::wstring` object
at rva 0x72c10 with the helper at 0x1900 (length at +0x10, capacity at +0x18, 16-bit NUL).
The parallel initializer at 0x1000 sets up the ReWire path
`System\Plugin\ReWire\FLReWire_x64.dll` in the `std::wstring` at rva 0x72bf0. Neither is a
runtime `LoadLibraryW` argument by itself; the loader uses the resolved path.

## 9. What this means for RustDAW

- The launcher is disposable. Its behaviour can be reproduced in a few hundred lines:
  platform init, Media Foundation check (if the engine still needs it), descriptor, engine
  load, one export call, one virtual call.
- The contract to preserve for a FL-compatible engine is:
  `CreateEngineInstance(0xC0, 0xEDE95A, host, &instance)`, where `host` is a 0x38-byte
  record with a 1/0 tag at +8/+0xC, a product name at +0x18 and a 32 KB ANSI path buffer
  at +0x30, and `instance` is the A object; slot 0 is teardown. The app lifetime is
  inside create; the Frida trace confirmed it for this build.
- The returned object (`TFruityInstanceA`) is the host's handle to the engine, not a
  plugin or a document. The engine owns the UI (its 78 forms are the UI surface in
  `00-triage.md` §6). The host has no other wait; it calls slot 0 and unloads.
- The signature check is anti-tamper around the engine DLL. It is not part of the API and
  should not be reproduced in RustDAW.
- The Media Foundation check is a real runtime dependency of this engine build. RustDAW's
  own engine will choose its decoders, so the check belongs to the compatibility launcher,
  not to the DAW core.

## 10. Closure

| Item | Result |
|------|--------|
| PE identity, imports, sections | read (`host.triage.txt`) |
| startup chain entry -> 0x7560 -> 0x62a0 | read |
| Media Foundation gate | read: `MFStartup(0x20070, 1)`, only `E_NOTIMPL` fails |
| host descriptor 0x38 bytes | read: 3 thunks, 1/0 tag, product name, 32 KB path buffer |
| engine path selection and signature check | read: `ShowEngineChoice`, `WinVerifyTrust`, Crypt32 chain, nested-signature OID |
| export call | read: `CreateEngineInstance(0xC0, 0xEDE95A, host, &instance)` |
| returned object and slot 0 | read: `TFruityInstanceA`; slot 0 is the teardown chain |
| three thunks | shape read; interface name not in the host |
| status 2 | accepted by the host; no producer in the export |
| finalizer entered twice | confirmed in W slot 0; repeat cleanup is the remaining reading |

The launcher is fully mapped at the level RustDAW needs. The open items below are
boundaries, not missing work in this subsystem: they need the engine's runtime interface
names, a second host build or a runtime trace, none of which the static host provides.

## 11. Open questions

1. The three host thunks at 0x7520/0x7530/0x7540 have a known shape, but the interface
   name is not in the host. A runtime trace of the engine's calls through the descriptor
   is the only way to name it.
2. `ShowEngineChoice`: the returned string is copied into the verified engine path. Whether
   it is a path, a file name or a build variant needs a run of that export.
3. The instance classes are resolved: `TFruityInstanceA`/`W`, 20 slots
   (`04-engine-instance.md`). 0x11C60F0 holds W; 0xDC2790 is a finalizer. The semantics of
   W slots 1-19 are still open in `04`.
4. Why the host accepts status 2 as well as 0, and what produces 2.
5. Slot 0 is the teardown chain and destroys both wrappers. Why 0xDC2790 is entered twice
   is open; the second entry is a repeat cleanup candidate.

## 12. Reproduction

```bash
reference-host=/c/Users/user/RustDAW/reference/reference-host.exe
py -3 tools/pe_triage.py "$reference-host" > docs/re-notes/dumps/host.triage.txt
py -3 tools/disasm_at.py "$reference-host" --rva 0x7560 --count 300 > docs/re-notes/dumps/host-launch.disasm.txt
py -3 tools/disasm_at.py "$reference-host" --rva 0x62a0 --count 1200 > docs/re-notes/dumps/host-loader.disasm.txt
py -3 tools/disasm_at.py "$reference-host" --rva 0x5d80 --count 350 > docs/re-notes/dumps/host-engine-probe.disasm.txt
py -3 tools/xref.py "$reference-host" callers 0x7560
```

Dumps:

| File | Content |
|------|---------|
| `dumps/host.triage.txt` | full PE triage: headers, imports, version, functions, strings |
| `dumps/host-launch.disasm.txt` | 0x7560, Media Foundation check, descriptor, instance call |
| `dumps/host-loader.disasm.txt` | 0x62a0, path build, signature check, `CreateEngineInstance` call |
| `dumps/host-engine-probe.disasm.txt` | 0x5d80, candidate load and `ShowEngineChoice` |
| `dumps/host-thunks.disasm.txt` | 0x7520/0x7530/0x7540 exact bodies |
