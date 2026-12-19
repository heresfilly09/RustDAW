#![forbid(unsafe_code)]
//! Rust clones of the FL Studio stock effects and generators.
//!
//! Each module is a safe-Rust DSP model with unit tests. Effects implement
//! `rustdaw_engine::graph::Processor`; generators implement
//! `rustdaw_engine::Instrument`; editors and routing models expose plain data
//! APIs. The reverse-engineering notes live in
//! `docs/re-notes/21-fl-stock-plugins-re.md`.
//!
//! - `gross_beat`: time and volume manipulation effect.
//! - `soundgoodizer`: simple loudness enhancer.
//! - `maximus`: three-band compressor and limiter.
//! - `parametric_eq2`: seven-band visual parametric EQ.
//! - `fruity_limiter`: compressor/limiter with envelope data.
//! - `three_osc`: three-oscillator synth.
//! - `sytrus`: six-operator FM/RM synth with a modulation matrix.
//! - `flex`: preset-based instrument.
//! - `directwave`: multi-layer sampler.
//! - `fpc`: drum pad controller.
//! - `slicex`: beat slicer.
//! - `edison`: audio editor model.
//! - `patcher`: visual signal routing graph.
//! - `dashboard`: MIDI controller mapping.

pub mod dashboard;
pub mod directwave;
pub mod edison;
pub mod flex;
pub mod fpc;
pub mod fruity_limiter;
pub mod gross_beat;
pub mod maximus;
pub mod parametric_eq2;
pub mod patcher;
pub mod slicex;
pub mod soundgoodizer;
pub mod sytrus;
pub mod three_osc;

pub use dashboard::{ControlSurface, LearnRequest, Mapping, MappingCurve, MidiSource, ParamUpdate};
pub use directwave::{
    DirectWave, FilterSettings as DirectWaveFilter, LayerZone, LoopMode, SampleData,
};
pub use edison::{EdisonBuffer, EdisonClipboard, EdisonStats, FadeCurve, TimeStretchMode};
pub use flex::{presets as flex_presets, Flex, FlexCategory, FlexOsc, FlexPreset, LayerWave};
pub use fpc::{Fpc, FpcPad, PadLayer, PadState, BANKS as FPC_BANKS, PADS as FPC_PADS};
pub use fruity_limiter::{FruityLimiter, FruityLimiterParams, LimiterMode, ENVELOPE_POINTS};
pub use gross_beat::{GrossBeat, GrossBeatParams, GrossBeatPattern};
pub use maximus::{Maximus, MaximusBand, MaximusBandParams, MaximusParams, MAXIMUS_BANDS};
pub use parametric_eq2::{
    Eq2Band, Eq2BandType, ParametricEq2, BAND_COLORS, BAND_NAMES, DEFAULT_EQ2_BANDS, EQ2_BANDS,
};
pub use patcher::{Connection, NodeKind, NodeParams, Patcher, PatcherDocument, PatcherNode};
pub use slicex::{Slice, SliceSample, Slicex, DEFAULT_ROOT_KEY, MAX_SLICES};
pub use soundgoodizer::{Soundgoodizer, SoundgoodizerMode, SoundgoodizerParams};
pub use sytrus::{
    EnvStage, ModMode, MultiEnv, Sytrus, SytrusFilter, SytrusOperator, SytrusPreset, OPERATORS,
    PRESET_NAMES as SYTRUS_PRESETS,
};
pub use three_osc::{FilterSettings as ThreeOscFilter, LfoSettings, LfoTarget, OscWave, ThreeOsc};

use core::fmt;

/// An error from a stock plugin model. It names the rejected value.
#[derive(Clone, Debug, PartialEq)]
pub enum StockError {
    /// A sample rate is outside `8000..=384000`.
    InvalidSampleRate(u32),
    /// A parameter is outside its range or is not finite.
    InvalidValue {
        /// Parameter name.
        field: &'static str,
        /// Rejected value.
        value: f32,
    },
    /// An index is outside its array.
    InvalidIndex(usize),
    /// A buffer or sample set is empty.
    Empty,
    /// A buffer is longer than the model accepts.
    TooLong {
        /// Requested length.
        len: usize,
        /// Largest accepted length.
        limit: usize,
    },
}

impl fmt::Display for StockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSampleRate(rate) => write!(f, "invalid sample rate {rate}"),
            Self::InvalidValue { field, value } => write!(f, "invalid {field} value {value}"),
            Self::InvalidIndex(index) => write!(f, "invalid index {index}"),
            Self::Empty => f.write_str("buffer is empty"),
            Self::TooLong { len, limit } => {
                write!(f, "buffer has {len} frames, limit {limit}")
            }
        }
    }
}

impl std::error::Error for StockError {}

/// Check a sample rate for every model.
pub(crate) fn check_rate(sample_rate: u32) -> Result<(), StockError> {
    if !(8_000..=384_000).contains(&sample_rate) {
        return Err(StockError::InvalidSampleRate(sample_rate));
    }
    Ok(())
}
