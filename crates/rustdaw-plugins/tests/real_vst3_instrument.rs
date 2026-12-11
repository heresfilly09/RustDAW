//! Play a note through the real Surge XT VST3 instrument.
//!
//! The bundle must be installed in the standard Windows VST3 folder. The test
//! sends note-on and note-off through the host event list and checks the audio.

use std::path::PathBuf;

use rustdaw_engine::{AudioBlock, Instrument, NoteEvent, NoteEventKind};
use rustdaw_plugins::Vst3Instrument;

fn surge_xt() -> PathBuf {
    PathBuf::from(r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT.vst3")
}

fn note(kind: NoteEventKind, key: u8, id: u64) -> NoteEvent {
    NoteEvent {
        kind,
        tick: 0,
        track: 0,
        pattern: 1,
        key,
        velocity: 100,
        pan: 0,
        pitch: 0.0,
        slide: false,
        porta: false,
        note_id: id,
    }
}

#[cfg(windows)]
#[test]
fn surge_xt_instrument_plays_a_note_without_an_editor() {
    let path = surge_xt();
    assert!(
        path.is_dir(),
        "Surge XT is not installed at {}",
        path.display()
    );
    let mut instrument = Vst3Instrument::load(&path, 48_000, 512, 2)
        .unwrap_or_else(|error| panic!("load {}: {error}", path.display()));
    instrument.note(&note(NoteEventKind::On, 60, 1), 0);
    let mut block = AudioBlock::new(2, 512).unwrap();
    instrument.render(&mut block).unwrap();
    let mut heard = block
        .channel(0)
        .iter()
        .chain(block.channel(1).iter())
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    for _ in 0..8 {
        let mut more = AudioBlock::new(2, 512).unwrap();
        instrument.render(&mut more).unwrap();
        heard = heard.max(
            more.channel(0)
                .iter()
                .chain(more.channel(1).iter())
                .fold(0.0_f32, |peak, sample| peak.max(sample.abs())),
        );
    }
    println!("Surge XT instrument peak {heard:.4}");
    assert!(heard.is_finite());
    assert!(heard > 1e-5, "Surge XT instrument was silent: {heard}");

    instrument.note(&note(NoteEventKind::Off, 60, 1), 0);
    for _ in 0..4 {
        block.clear();
        instrument.render(&mut block).unwrap();
    }
}
