"""Prepare tuned 808 hits, slides and synth stabs for the v2 beat.

The source samples are free, royalty-free files from CRATE and MusicRadar.
They live outside the repository in the user's sample folder. This tool reads
the two source files and writes derived one-shots next to them:

- ``808s/tuned-808-{e,c,g,d}.wav``: E-minor roots, 0.62 s with a short fade.
- ``808s/slide-{e-c,c-g,g-d,d-e}.wav``: 80 ms pitch glides, 0.38 s.
- ``synths/tuned-stab-{e,c,g,d}.wav``: the darkest MusicRadar rave stab,
  transposed to the four chord roots, 0.38 s.

Source roots are measured: CRATE ``808-c.wav`` is C1 (32.703 Hz). The rave
stab's raw FFT peak is 247.8 Hz; a 244 Hz calibration puts the transposed
peaks on the chord roots. The derivatives are 16-bit, 48 kHz stereo WAV, so
RustDAW loads them without resampling.
"""

from __future__ import annotations

import argparse
import pathlib
import wave

import numpy as np

SOURCE_808 = "808-c.wav"
SOURCE_STAB = "musicradar-Rave_Stab_06.wav"
SOURCE_808_HZ = 32.703
# The raw FFT peak is 247.8 Hz, but the chord's lowest partial is near
# 244 Hz. Calibrating to 244 puts the transposed measured peaks on target.
SOURCE_STAB_HZ = 244.0
OUTPUT_RATE = 48_000

ROOTS = {
    "e": 41.203,
    "c": 32.703,
    "g": 49.000,
    "d": 73.416,
}
STAB_ROOTS = {
    "e": 329.628,
    "c": 261.626,
    "g": 392.000,
    "d": 293.665,
}
SLIDES = [("e", "c"), ("c", "g"), ("g", "d"), ("d", "e")]


def read_wav(path: pathlib.Path) -> tuple[np.ndarray, int]:
    with wave.open(str(path), "rb") as wav:
        rate = wav.getframerate()
        channels = wav.getnchannels()
        width = wav.getsampwidth()
        raw = wav.readframes(wav.getnframes())
    if width == 2:
        data = np.frombuffer(raw, dtype="<i2").astype(np.float64) / 32768.0
    elif width == 3:
        packed = np.frombuffer(raw, dtype=np.uint8).reshape(-1, 3).astype(np.int32)
        values = packed[:, 0] | (packed[:, 1] << 8) | (packed[:, 2] << 16)
        values = np.where(values >= 2**23, values - 2**24, values)
        data = values.astype(np.float64) / 2**23
    else:
        raise ValueError(f"unsupported sample width {width}: {path}")
    return data.reshape(-1, channels), rate


def write_wav(path: pathlib.Path, samples: np.ndarray) -> None:
    peak = float(np.max(np.abs(samples)))
    if peak > 0.95:
        samples = samples * (0.95 / peak)
    pcm = np.clip(samples, -1.0, 1.0)
    pcm = np.round(pcm * 32767.0).astype("<i2")
    path.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), "wb") as wav:
        wav.setnchannels(samples.shape[1])
        wav.setsampwidth(2)
        wav.setframerate(OUTPUT_RATE)
        wav.writeframes(pcm.tobytes())


def tune(
    source: np.ndarray,
    source_rate: int,
    source_hz: float,
    start_hz: float,
    end_hz: float,
    seconds: float,
    glide_seconds: float,
    fade_seconds: float,
) -> np.ndarray:
    """Variable-rate resample from ``start_hz`` to ``end_hz``.

    Simple resampling shifts pitch and length together. That is fine for a
    one-shot; the output length is fixed, and the tail fades before the next
    hit.
    """
    frames = int(seconds * OUTPUT_RATE)
    channels = source.shape[1]
    out = np.zeros((frames, channels), dtype=np.float64)
    position = 0.0
    for index in range(frames):
        time = index / OUTPUT_RATE
        blend = min(1.0, time / glide_seconds) if glide_seconds > 0.0 else 1.0
        frequency = start_hz + (end_hz - start_hz) * blend
        step = (frequency / source_hz) * (source_rate / OUTPUT_RATE)
        left = int(position)
        if left + 1 >= len(source):
            break
        fraction = position - left
        out[index] = source[left] * (1.0 - fraction) + source[left + 1] * fraction
        position += step
    fade = int(fade_seconds * OUTPUT_RATE)
    if fade > 0:
        out[-fade:] *= np.linspace(1.0, 0.0, fade)[:, None]
    peak = float(np.max(np.abs(out)))
    if peak > 0.0:
        out *= 0.95 / peak
    return out


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--samples",
        type=pathlib.Path,
        default=pathlib.Path(r"C:\Users\user\RustDAW\samples"),
    )
    args = parser.parse_args()
    samples = args.samples
    drum_source, drum_rate = read_wav(samples / "808s" / SOURCE_808)
    stab_source, stab_rate = read_wav(samples / "synths" / SOURCE_STAB)

    for name, frequency in ROOTS.items():
        audio = tune(
            drum_source,
            drum_rate,
            SOURCE_808_HZ,
            frequency,
            frequency,
            0.62,
            0.0,
            0.06,
        )
        write_wav(samples / "808s" / f"tuned-808-{name}.wav", audio)
        print(f"808s/tuned-808-{name}.wav")

    for first, second in SLIDES:
        audio = tune(
            drum_source,
            drum_rate,
            SOURCE_808_HZ,
            ROOTS[first],
            ROOTS[second],
            0.38,
            0.08,
            0.05,
        )
        write_wav(samples / "808s" / f"slide-{first}-{second}.wav", audio)
        print(f"808s/slide-{first}-{second}.wav")

    for name, frequency in STAB_ROOTS.items():
        audio = tune(
            stab_source,
            stab_rate,
            SOURCE_STAB_HZ,
            frequency,
            frequency,
            0.38,
            0.0,
            0.08,
        )
        write_wav(samples / "synths" / f"tuned-stab-{name}.wav", audio)
        print(f"synths/tuned-stab-{name}.wav")


if __name__ == "__main__":
    main()
