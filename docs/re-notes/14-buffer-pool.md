# Buffer management and sample pools

Scope: subsystem 3. The resampler copy bodies are in `05-mixer-voices.md`
sections 4.5-4.10; this note covers the pool and waveform-cache layer.

## 1. Evidence

| Class | Unit | Size | Slots | Parent |
|-------|------|------|-------|--------|
| `TChannelSamplePool` | `ChannelSamplePool` | 128 | 0 | `TObject` |
| `TChannelSamplePoolItem` | `ChannelSamplePool` | 104 | 0 | `TObject` |
| `TChannelSamplePoolItemList` | `ChannelSamplePool` | 32 | 0 | `TObject` |
| `TProcessChannelPoolSamplePromise` | `ChannelSamplePool` | 48 | 2 | `TNonReferencedPromise` |
| `TChannelSampleLoopPoints` | `Channels` | 200 | 0 | `TObject` |
| `TResamplerCarry` | `Channels` | 40 | 0 | `TObject` |
| `TWaveformCacheProcessorIntf` | `il.WaveformCacheProcessor` | 16 | 7 | `TObject` |
| `TWaveformCacheProcessor` | `il.WaveformCacheProcessor` | 48 | 7 | `TWaveformCacheProcessorIntf` |
| `TWaveformCacheComputeJob` | `il.WaveformCacheProcessor` | 72 | 1 | `TObject` |
| `TWaveformCacheComputeJobImpl` | `il.WaveformCacheProcessor` | 96 | 1 | `TWaveformCacheComputeJob` |
| `TMipmapJobQueue` | `il.WaveformCacheProcessor` | 64 | 0 | `TObject` |
| `TAudioBuffer` | `AudioComponents` | 88 | 7 | `TZComponent` |
| `TResampler` | `DSP_Resample` | 352 | 1 | `TElastiqueResampleSourceInputProvider` |

Strings: `Buffer length`, `Buffer length %dsmp (%dms)`, `Buffer length (DS)`,
`WaveformCacheProcessor`, `ChannelSamplePool`, `(processing peaks)`.

## 2. Reading

The pool is a 128-byte owner with a 104-byte item and a 32-byte item list. A
48-byte promise (`TProcessChannelPoolSamplePromise`) runs the asynchronous
sample load. The waveform cache is a 48-byte interface object with a 7-slot
vtable, a 72-byte compute job and an implementation at 96 bytes. A 64-byte
mipmap job queue feeds worker threads (`TWorkerThread`, 128 bytes, 4 slots).

The resampler owns the sample staging buffer and its cached range. The layout
is the `Buffer` prefix: frame shift at `+0x48`, source at `+0x40`, allocation
at `+0x108`, backward write ceiling at `+0x110`, staging count `+0xE4`, loop
window `+0x60`/`+0x68`, loop flag `+0x74`, callback table at `+0xF0` and the
auxiliary stretch object at `+0xF8`. `05` sections 4.5-4.10 give the field
evidence and the two-pass copy.

## 3. Limits

1. The pool item fields are not read; only the sizes and the promise shape are
   known.
2. The waveform-cache slots are not decoded. The class names and the
   `(processing peaks)` string are the evidence.
3. The mipmap queue and worker thread are named, not read.
4. The pool lifetime and the cache eviction policy are open.

## 4. Rust mapping

`rustdaw-mixer::Buffer` keeps the same `BufferGeometry` (base, ceiling, byte
size, mode, frame shift, staging count, cached range) and the two-pass
`stage_block` copy. `rustdaw-engine::AudioBlock` is the fixed planar buffer.
The asynchronous pool and the mipmap cache are not reproduced; RustDAW loads
samples before render, so the pool job is outside the audio thread.

## 5. Reproduce

```bash
py -3 tools/rtti_map.py reference/reference-engine.dll --unit ChannelSamplePool
py -3 tools/rtti_map.py reference/reference-engine.dll --unit il.WaveformCacheProcessor
py -3 tools/rtti_map.py reference/reference-engine.dll --class TResampler
```
