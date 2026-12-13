//! Built-in instrument presets selected by name.
//!
//! A project saves one instrument name per track. These names build the sounds
//! that ship with RustDAW without a plugin:
//!
//! - `drums`: a trap kit on notes 36 (kick), 38 (snare/clap), 39 (rim),
//!   42 (closed hat) and 46 (open hat).
//! - `808`: tuned 808 pads on the E-minor notes 28 (E1), 23 (B0) and 19 (G0)
//!   and on the D-minor roots 26 (D1), 29 (F1), 31 (G1) and 33 (A1), plus
//!   22 (Bb0). The pads share a choke group, so a slide note retunes the
//!   ringing voice.
//! - `fm`: the dark plucked FM lead.
//! - `pad`: the detuned subtractive pad.
//! - `synth`: the bright subtractive lead.
//!
//! Any other name returns `None`, so the caller keeps its sine fallback.

use core::f32::consts::TAU;

use rustdaw_engine::Instrument;

use crate::{
    Adsr, DrumMachine, DrumPad, FilterType, FmOperator, FmSynth, InstrumentError, LfoTarget,
    Sample, SubSynth, SynthParams, Waveform,
};

/// Build the built-in instrument named by `name`, or `None` for a name that is
/// not built in. The returned instrument uses `sample_rate`.
pub fn preset_instrument(
    name: &str,
    sample_rate: u32,
) -> Result<Option<Box<dyn Instrument>>, InstrumentError> {
    let instrument: Option<Box<dyn Instrument>> = match name.trim().to_ascii_lowercase().as_str() {
        "drums" | "drum machine" => Some(Box::new(trap_kit(sample_rate)?)),
        "808" | "808 bass" => Some(Box::new(bass_808(sample_rate)?)),
        "fm" | "fm synth" | "pluck" => Some(Box::new(fm_pluck(sample_rate)?)),
        "pad" => Some(Box::new(pad_synth(sample_rate)?)),
        "synth" => Some(Box::new(lead_synth(sample_rate)?)),
        _ => None,
    };
    Ok(instrument)
}

/// A sixteen-pad trap kit with synthesized samples.
fn trap_kit(sample_rate: u32) -> Result<DrumMachine, InstrumentError> {
    let mut machine = DrumMachine::new(sample_rate)?;
    // The default pads already sit on notes 36..=51, so use their own slots.
    let pads: [(usize, u8, Vec<f32>, f32, i8); 5] = [
        (0, 36, kick_sample(sample_rate), 1.0, 0),
        (2, 38, clap_sample(sample_rate), 0.85, 4),
        (3, 39, rim_sample(sample_rate), 0.7, -10),
        (6, 42, hat_sample(sample_rate, false), 0.62, 6),
        (10, 46, hat_sample(sample_rate, true), 0.5, -6),
    ];
    for (index, note, data, gain, pan) in pads {
        let sample = machine.add_sample(Sample::new(data, sample_rate, 60)?)?;
        let mut pad = DrumPad::new(note);
        pad.sample = Some(sample);
        pad.gain = gain;
        pad.pan = pan;
        if note == 42 || note == 46 {
            // The closed hat chokes the open hat.
            pad.choke = 1;
        }
        machine.set_pad(index, pad)?;
    }
    machine.set_gain(0.8)?;
    Ok(machine)
}

/// Tuned, overdriven 808 pads with a long tail. The first three cover E minor,
/// the rest add the D-minor roots so a project can stay in D minor.
fn bass_808(sample_rate: u32) -> Result<DrumMachine, InstrumentError> {
    let mut machine = DrumMachine::new(sample_rate)?;
    let pads: [(u8, f32); 8] = [
        (28, 41.203),
        (23, 30.868),
        (19, 24.500),
        (26, 36.708),
        (29, 43.654),
        (31, 49.000),
        (33, 55.000),
        (22, 29.135),
    ];
    for (index, (note, hz)) in pads.into_iter().enumerate() {
        let sample =
            machine.add_sample(Sample::new(bass_sample(sample_rate, hz), sample_rate, 60)?)?;
        let mut pad = DrumPad::new(note);
        pad.sample = Some(sample);
        pad.gain = 0.9;
        // One 808 at a time: a slide note retunes the ringing voice.
        pad.choke = 2;
        machine.set_pad(index, pad)?;
    }
    machine.set_gain(0.65)?;
    Ok(machine)
}

/// A dark FM pluck with two detuned modulators.
fn fm_pluck(sample_rate: u32) -> Result<FmSynth, InstrumentError> {
    let mut synth = FmSynth::new(sample_rate)?;
    synth.set_algorithm(0)?;
    synth.set_gain(0.45)?;

    let mut carrier = FmOperator::carrier(1.0);
    carrier.adsr = Adsr {
        attack: 0.004,
        decay: 0.28,
        sustain: 0.0,
        release: 0.2,
    };
    synth.set_operator(0, carrier)?;

    let mut first = FmOperator::modulator(2.0);
    first.level = 0.5;
    first.detune_cents = 7.0;
    first.adsr = Adsr {
        attack: 0.002,
        decay: 0.16,
        sustain: 0.0,
        release: 0.1,
    };
    synth.set_operator(1, first)?;

    let mut second = FmOperator::modulator(3.0);
    second.level = 0.18;
    second.detune_cents = -7.0;
    second.adsr = Adsr {
        attack: 0.002,
        decay: 0.1,
        sustain: 0.0,
        release: 0.08,
    };
    synth.set_operator(2, second)?;
    Ok(synth)
}

/// A slow, detuned pad with a gentle filter LFO.
fn pad_synth(sample_rate: u32) -> Result<SubSynth, InstrumentError> {
    let params = SynthParams {
        osc1_wave: Waveform::Saw,
        osc1_fine: -7.0,
        osc2_wave: Waveform::Saw,
        osc2_fine: 7.0,
        osc_mix: 0.5,
        filter: FilterType::LowPass,
        cutoff_hz: 1_150.0,
        resonance: 0.12,
        filter_env: 0.25,
        amp: Adsr {
            attack: 0.55,
            decay: 1.2,
            sustain: 0.75,
            release: 1.4,
        },
        lfo_wave: Waveform::Sine,
        lfo_rate_hz: 0.25,
        lfo_amount: 0.15,
        lfo_target: LfoTarget::Filter,
        gain: 0.16,
        ..SynthParams::default()
    };
    SubSynth::new(sample_rate, params)
}

/// The bright two-oscillator lead used by the demo runner.
fn lead_synth(sample_rate: u32) -> Result<SubSynth, InstrumentError> {
    let params = SynthParams {
        osc1_wave: Waveform::Saw,
        osc2_wave: Waveform::Square,
        osc_mix: 0.35,
        cutoff_hz: 1_600.0,
        resonance: 0.35,
        filter_env: 0.6,
        amp: Adsr {
            attack: 0.01,
            decay: 0.15,
            sustain: 0.6,
            release: 0.2,
        },
        gain: 0.3,
        ..SynthParams::default()
    };
    SubSynth::new(sample_rate, params)
}

/// A pitch-swept, overdriven kick.
fn kick_sample(rate: u32) -> Vec<f32> {
    let frames = (rate as f32 * 0.85) as usize;
    let mut noise = Noise::new(0x1234_5678);
    let mut phase = 0.0_f32;
    let mut data = Vec::with_capacity(frames);
    for index in 0..frames {
        let time = index as f32 / rate as f32;
        let frequency = 44.0 + 150.0 * (-time * 28.0).exp();
        phase += TAU * frequency / rate as f32;
        let body = phase.sin() * (-time * 5.2).exp();
        let sub = (phase * 0.5).sin() * (-time * 4.0).exp() * 0.3;
        let click = noise.next() * (-time * 180.0).exp() * 0.3;
        data.push(((body * 1.6 + sub + click).tanh() * 0.9).clamp(-1.0, 1.0));
    }
    fade_out(&mut data, rate);
    data
}

/// Noise bursts plus a short body, for a snare and clap hybrid.
fn clap_sample(rate: u32) -> Vec<f32> {
    let frames = (rate as f32 * 0.5) as usize;
    let mut noise = Noise::new(0x51A3_9C2D);
    let mut low = 0.0_f32;
    let mut data = Vec::with_capacity(frames);
    for index in 0..frames {
        let time = index as f32 / rate as f32;
        let raw = noise.next();
        low = low * 0.85 + raw * 0.15;
        let high = raw - low;
        let burst = |at: f32| {
            if time >= at {
                (-(time - at) * 55.0).exp()
            } else {
                0.0
            }
        };
        let env = burst(0.0) + 0.8 * burst(0.011) + 0.6 * burst(0.023);
        let body = (TAU * 190.0 * time).sin() * (-time * 20.0).exp() * 0.25;
        data.push(((high * 0.9 + body) * env).tanh() * 0.9);
    }
    fade_out(&mut data, rate);
    data
}

/// Bright metallic noise. The open hat rings longer than the closed hat.
fn hat_sample(rate: u32, open: bool) -> Vec<f32> {
    let seconds = if open { 0.45 } else { 0.09 };
    let frames = (rate as f32 * seconds) as usize;
    let mut noise = Noise::new(0x9E37_79B9);
    let mut low = 0.0_f32;
    let mut data = Vec::with_capacity(frames);
    let decay = if open { 12.0 } else { 85.0 };
    for index in 0..frames {
        let time = index as f32 / rate as f32;
        let raw = noise.next();
        low = low * 0.92 + raw * 0.08;
        let high = raw - low;
        let metal = (TAU * 3_150.0 * time).sin().signum() * 0.06
            + (TAU * 4_730.0 * time).sin().signum() * 0.04
            + (TAU * 6_310.0 * time).sin().signum() * 0.03;
        let env = (-time * decay).exp();
        data.push(((high * 0.8 + metal) * env * 0.7).clamp(-1.0, 1.0));
    }
    fade_out(&mut data, rate);
    data
}

/// A short wooden rim click.
fn rim_sample(rate: u32) -> Vec<f32> {
    let frames = (rate as f32 * 0.07) as usize;
    let mut noise = Noise::new(0x6D2B_79F5);
    let mut data = Vec::with_capacity(frames);
    for index in 0..frames {
        let time = index as f32 / rate as f32;
        let tone = (TAU * 1_750.0 * time).sin() * (-time * 90.0).exp();
        let click = noise.next() * (-time * 150.0).exp();
        data.push(((tone * 0.55 + click * 0.3) * 0.8).clamp(-1.0, 1.0));
    }
    fade_out(&mut data, rate);
    data
}

/// One long, overdriven 808 note at a fixed frequency.
fn bass_sample(rate: u32, hz: f32) -> Vec<f32> {
    let frames = (rate as f32 * 3.2) as usize;
    let mut noise = Noise::new(0x1BAD_B002);
    let mut phase = 0.0_f32;
    let mut data = Vec::with_capacity(frames);
    for index in 0..frames {
        let time = index as f32 / rate as f32;
        let bend = 1.0 + 0.06 * (-time * 55.0).exp();
        phase += TAU * hz * bend / rate as f32;
        let envelope = (1.0 - (-time * 400.0).exp()) * (-time * 0.7).exp();
        let body = phase.sin() + 0.25 * (phase * 2.0).sin() + 0.08 * (phase * 3.0).sin();
        let click = noise.next() * (-time * 300.0).exp() * 0.12;
        data.push(((body * 2.0).tanh() * 0.8 * envelope + click).clamp(-1.0, 1.0));
    }
    fade_out(&mut data, rate);
    data
}

fn fade_out(data: &mut [f32], rate: u32) {
    let fade = ((rate as f32 * 0.01) as usize).min(data.len());
    let start = data.len() - fade;
    for (index, sample) in data[start..].iter_mut().enumerate() {
        *sample *= 1.0 - index as f32 / fade as f32;
    }
}

/// A small deterministic white-noise source.
struct Noise(u32);

impl Noise {
    const fn new(seed: u32) -> Self {
        Self(seed | 1)
    }

    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustdaw_engine::{AudioBlock, NoteEvent, NoteEventKind};

    fn hit(key: u8) -> NoteEvent {
        NoteEvent {
            kind: NoteEventKind::On,
            tick: 0,
            track: 0,
            pattern: 1,
            key,
            velocity: 112,
            pan: 0,
            pitch: 0.0,
            slide: false,
            porta: false,
            note_id: 1,
        }
    }

    #[test]
    fn every_named_preset_builds_and_unknown_names_fall_back() {
        for name in ["drums", "808", "fm", "pad", "synth"] {
            assert!(
                preset_instrument(name, 48_000).unwrap().is_some(),
                "{name} did not build"
            );
        }
        assert!(preset_instrument("sine", 48_000).unwrap().is_none());
        assert!(preset_instrument("Surge XT", 48_000).unwrap().is_none());
    }

    #[test]
    fn the_808_preset_covers_the_d_minor_roots() {
        let mut machine = bass_808(48_000).unwrap();
        for key in [26, 29, 31, 33, 22] {
            assert!(
                machine.pad_for_note(key).is_some(),
                "the 808 has no pad for key {key}"
            );
        }
        machine.note(&hit(26), 0);
        let mut block = AudioBlock::new(2, 512).unwrap();
        machine.render(&mut block).unwrap();
        assert!(block.channel(0).iter().any(|sample| sample.abs() > 1e-3));
    }

    #[test]
    fn the_trap_kit_and_808_render_audible_notes() {
        let mut machine = trap_kit(48_000).unwrap();
        machine.note(&hit(36), 0);
        let mut block = AudioBlock::new(2, 512).unwrap();
        machine.render(&mut block).unwrap();
        assert!(block.channel(0).iter().any(|sample| sample.abs() > 1e-3));

        let mut bass = bass_808(48_000).unwrap();
        bass.note(&hit(28), 0);
        block.clear();
        bass.render(&mut block).unwrap();
        assert!(block.channel(0).iter().any(|sample| sample.abs() > 1e-3));
    }
}
