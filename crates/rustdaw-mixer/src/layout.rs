//! Exact `Mixer.Voices` class and slot layout.
//!
//! Source: `docs/re-notes/05-mixer-voices.md` sections 1 and 2, from
//! `reference-engine.dll` RTTI and VMT dumps. The RVAs below are image-relative,
//! like the reference dumps. They are identifiers, not callable addresses.
//!
//! The five Rust variants share a 17-entry virtual table. A sixth RTTI class,
//! `TMixVoice404`, is documented in `05-mixer-voices.md` but is not modelled
//! because no voice role is read. A class value is only a selector for the
//! reference layout; it is not a Rust trait object.

use core::fmt;

/// Number of virtual slots in every `Mixer.Voices` class.
pub const SLOT_COUNT: usize = 17;

/// RTTI class reference for `TMixVoice`.
pub const CLASS_REF_TMIXVOICE: u32 = 0x920DE8;
/// RTTI class reference for `TMixVoiceHybrid`.
pub const CLASS_REF_TMIXVOICE_HYBRID: u32 = 0x921678;
/// RTTI class reference for `TMixVoiceGenPlug`.
pub const CLASS_REF_TMIXVOICE_GENPLUG: u32 = 0x921140;
/// RTTI class reference for `TMixVoiceAudioClip`.
pub const CLASS_REF_TMIXVOICE_AUDIOCLIP: u32 = 0x921498;
/// RTTI class reference for `TMixVoiceAutomationClip`.
pub const CLASS_REF_TMIXVOICE_AUTOMATIONCLIP: u32 = 0x920F88;

/// Type-info reference for `TMixVoice`.
pub const TYPE_INFO_TMIXVOICE: u32 = 0x920E88;
/// Type-info reference for `TMixVoiceHybrid`.
pub const TYPE_INFO_TMIXVOICE_HYBRID: u32 = 0x921740;
/// Type-info reference for `TMixVoiceGenPlug`.
pub const TYPE_INFO_TMIXVOICE_GENPLUG: u32 = 0x9211E8;
/// Type-info reference for `TMixVoiceAudioClip`.
pub const TYPE_INFO_TMIXVOICE_AUDIOCLIP: u32 = 0x921570;
/// Type-info reference for `TMixVoiceAutomationClip`.
pub const TYPE_INFO_TMIXVOICE_AUTOMATIONCLIP: u32 = 0x921038;

/// Delphi instance size for `TMixVoice`.
pub const SIZE_TMIXVOICE: usize = 688;
/// Delphi instance size for `TMixVoiceHybrid`.
pub const SIZE_TMIXVOICE_HYBRID: usize = 760;
/// Delphi instance size for `TMixVoiceGenPlug`.
pub const SIZE_TMIXVOICE_GENPLUG: usize = 688;
/// Delphi instance size for `TMixVoiceAudioClip`.
pub const SIZE_TMIXVOICE_AUDIOCLIP: usize = 960;
/// Delphi instance size for `TMixVoiceAutomationClip`.
pub const SIZE_TMIXVOICE_AUTOMATIONCLIP: usize = 920;

/// Base-class slot table, in slot order 0..16.
pub const BASE_SLOT_ADDRESSES: [u32; SLOT_COUNT] = [
    0x9285E0, 0x924E90, 0x924EA0, 0x925430, 0x925190, 0x92BA00, 0x92BA20, 0x92BD10, 0x924690,
    0x927040, 0x92BCD0, 0x92B800, 0x92B7B0, 0x924EB0, 0x924EC0, 0x9245E0, 0x92BD40,
];

/// `TMixVoiceHybrid` slot table, in slot order 0..16.
pub const HYBRID_SLOT_ADDRESSES: [u32; SLOT_COUNT] = [
    0x928810, 0x924E90, 0x924EA0, 0x926A90, 0x9251E0, 0x92BA00, 0x92BA20, 0x92BD10, 0x924690,
    0x927040, 0x92BD00, 0x92B800, 0x926A60, 0x928A10, 0x928BE0, 0x928700, 0x92BD40,
];

/// `TMixVoiceGenPlug` slot table, in slot order 0..16.
pub const GENPLUG_SLOT_ADDRESSES: [u32; SLOT_COUNT] = [
    0x9285F0, 0x924E90, 0x924EA0, 0x925430, 0x925190, 0x92BA00, 0x92BA20, 0x92BD10, 0x924690,
    0x927040, 0x92BCD0, 0x92B800, 0x92B7B0, 0x924EB0, 0x924EC0, 0x9245E0, 0x92BD40,
];

/// `TMixVoiceAudioClip` slot table, in slot order 0..16.
pub const AUDIOCLIP_SLOT_ADDRESSES: [u32; SLOT_COUNT] = [
    0x928D30, 0x924EE0, 0x924EA0, 0x925440, 0x9251A0, 0x92BA30, 0x92BA40, 0x92BD20, 0x926150,
    0x925E30, 0x92BCD0, 0x92B980, 0x926950, 0x926B90, 0x927030, 0x928C00, 0x92BD60,
];

/// `TMixVoiceAutomationClip` slot table, in slot order 0..16.
pub const AUTOMATIONCLIP_SLOT_ADDRESSES: [u32; SLOT_COUNT] = [
    0x928630, 0x924ED0, 0x9250D0, 0x925430, 0x925190, 0x92BA00, 0x92BA20, 0x92BD10, 0x924690,
    0x925DC0, 0x92BCD0, 0x92B990, 0x92B7B0, 0x924EB0, 0x924EC0, 0x9245E0, 0x92BD40,
];

/// All five voice classes, in the order used by the slot tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum VoiceKind {
    Base = 0,
    Hybrid = 1,
    GenPlug = 2,
    AudioClip = 3,
    AutomationClip = 4,
}

impl VoiceKind {
    /// All classes in table order.
    pub const ALL: [Self; 5] = [
        Self::Base,
        Self::Hybrid,
        Self::GenPlug,
        Self::AudioClip,
        Self::AutomationClip,
    ];

    /// In-memory instance size in bytes.
    pub const fn size(self) -> usize {
        match self {
            Self::Base | Self::GenPlug => SIZE_TMIXVOICE,
            Self::Hybrid => SIZE_TMIXVOICE_HYBRID,
            Self::AudioClip => SIZE_TMIXVOICE_AUDIOCLIP,
            Self::AutomationClip => SIZE_TMIXVOICE_AUTOMATIONCLIP,
        }
    }

    /// RTTI class reference.
    pub const fn class_ref(self) -> u32 {
        match self {
            Self::Base => CLASS_REF_TMIXVOICE,
            Self::Hybrid => CLASS_REF_TMIXVOICE_HYBRID,
            Self::GenPlug => CLASS_REF_TMIXVOICE_GENPLUG,
            Self::AudioClip => CLASS_REF_TMIXVOICE_AUDIOCLIP,
            Self::AutomationClip => CLASS_REF_TMIXVOICE_AUTOMATIONCLIP,
        }
    }

    /// RTTI type-info reference.
    pub const fn type_info(self) -> u32 {
        match self {
            Self::Base => TYPE_INFO_TMIXVOICE,
            Self::Hybrid => TYPE_INFO_TMIXVOICE_HYBRID,
            Self::GenPlug => TYPE_INFO_TMIXVOICE_GENPLUG,
            Self::AudioClip => TYPE_INFO_TMIXVOICE_AUDIOCLIP,
            Self::AutomationClip => TYPE_INFO_TMIXVOICE_AUTOMATIONCLIP,
        }
    }

    /// Slot table for this class.
    pub const fn slots(self) -> &'static [u32; SLOT_COUNT] {
        match self {
            Self::Base => &BASE_SLOT_ADDRESSES,
            Self::Hybrid => &HYBRID_SLOT_ADDRESSES,
            Self::GenPlug => &GENPLUG_SLOT_ADDRESSES,
            Self::AudioClip => &AUDIOCLIP_SLOT_ADDRESSES,
            Self::AutomationClip => &AUTOMATIONCLIP_SLOT_ADDRESSES,
        }
    }

    /// Address of one slot, or `None` for an index above 16.
    pub fn slot_address(self, slot: Slot) -> u32 {
        self.slots()[slot.index()]
    }

    /// Parent class. Four classes derive from `TMixVoice`.
    pub const fn parent(self) -> Option<Self> {
        match self {
            Self::Base => None,
            Self::Hybrid | Self::GenPlug | Self::AudioClip | Self::AutomationClip => {
                Some(Self::Base)
            }
        }
    }

    /// Stable name from the reference RTTI.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Base => "TMixVoice",
            Self::Hybrid => "TMixVoiceHybrid",
            Self::GenPlug => "TMixVoiceGenPlug",
            Self::AudioClip => "TMixVoiceAudioClip",
            Self::AutomationClip => "TMixVoiceAutomationClip",
        }
    }

    /// Convert the class marker found in `Mixer.Voices`.
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Base),
            1 => Some(Self::Hybrid),
            2 => Some(Self::GenPlug),
            3 => Some(Self::AudioClip),
            4 => Some(Self::AutomationClip),
            _ => None,
        }
    }
}

/// A virtual slot index, 0 through 16.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Slot(u8);

impl Slot {
    /// Build a slot from an index. Values above 16 are rejected.
    pub const fn new(index: u8) -> Option<Self> {
        if index < SLOT_COUNT as u8 {
            Some(Self(index))
        } else {
            None
        }
    }

    /// Zero-based index.
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// Address of this slot in the given class table.
    pub fn address(self, kind: VoiceKind) -> u32 {
        kind.slot_address(self)
    }

    /// True if this slot differs from the base class.
    pub fn is_override(self, kind: VoiceKind) -> bool {
        kind.slot_address(self) != BASE_SLOT_ADDRESSES[self.index()]
    }
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_sizes_match_the_reference() {
        assert_eq!(VoiceKind::Base.size(), 688);
        assert_eq!(VoiceKind::Hybrid.size(), 760);
        assert_eq!(VoiceKind::GenPlug.size(), 688);
        assert_eq!(VoiceKind::AudioClip.size(), 960);
        assert_eq!(VoiceKind::AutomationClip.size(), 920);
    }

    #[test]
    fn class_refs_match_the_reference() {
        assert_eq!(VoiceKind::Base.class_ref(), 0x920DE8);
        assert_eq!(VoiceKind::Hybrid.class_ref(), 0x921678);
        assert_eq!(VoiceKind::GenPlug.class_ref(), 0x921140);
        assert_eq!(VoiceKind::AudioClip.class_ref(), 0x921498);
        assert_eq!(VoiceKind::AutomationClip.class_ref(), 0x920F88);
    }

    #[test]
    fn shared_slots_are_real_inheritance_evidence() {
        for kind in [
            VoiceKind::Base,
            VoiceKind::Hybrid,
            VoiceKind::GenPlug,
            VoiceKind::AudioClip,
        ] {
            assert_eq!(kind.slots()[2], 0x924EA0);
        }
        assert_eq!(VoiceKind::AutomationClip.slots()[2], 0x9250D0);
        for kind in [
            VoiceKind::Base,
            VoiceKind::Hybrid,
            VoiceKind::GenPlug,
            VoiceKind::AutomationClip,
        ] {
            assert_eq!(kind.slots()[16], 0x92BD40);
        }
        assert_eq!(VoiceKind::AudioClip.slots()[16], 0x92BD60);
        assert_eq!(VoiceKind::Base.slots()[0], 0x9285E0);
        assert_eq!(VoiceKind::Hybrid.slots()[0], 0x928810);
        assert_eq!(VoiceKind::GenPlug.slots()[0], 0x9285F0);
        assert_eq!(VoiceKind::AudioClip.slots()[0], 0x928D30);
        assert_eq!(VoiceKind::AutomationClip.slots()[0], 0x928630);
    }

    #[test]
    fn audio_clip_render_and_factory_slots_are_exact() {
        let audio = VoiceKind::AudioClip;
        assert_eq!(audio.slots()[13], 0x926B90);
        assert_eq!(audio.slots()[15], 0x928C00);
    }

    #[test]
    fn every_slot_index_is_addressable_and_bounded() {
        for (index, expected) in BASE_SLOT_ADDRESSES.iter().enumerate() {
            let slot = Slot::new(index as u8).expect("valid slot");
            assert_eq!(slot.index(), index);
            assert_eq!(slot.address(VoiceKind::Base), *expected);
        }
        assert!(Slot::new(17).is_none());
        assert!(Slot::new(255).is_none());
    }

    #[test]
    fn override_flags_follow_the_table() {
        let slot_0 = Slot::new(0).unwrap();
        let slot_2 = Slot::new(2).unwrap();
        assert!(slot_0.is_override(VoiceKind::GenPlug));
        assert!(!slot_2.is_override(VoiceKind::GenPlug));
        assert!(!slot_2.is_override(VoiceKind::Hybrid));
    }

    #[test]
    fn parent_links_match_the_rtti() {
        assert_eq!(VoiceKind::Base.parent(), None);
        for kind in &VoiceKind::ALL[1..] {
            assert_eq!(kind.parent(), Some(VoiceKind::Base));
        }
    }

    #[test]
    fn class_marker_round_trips() {
        for kind in VoiceKind::ALL {
            assert_eq!(VoiceKind::from_u8(kind as u8), Some(kind));
        }
        assert_eq!(VoiceKind::from_u8(5), None);
    }
}
