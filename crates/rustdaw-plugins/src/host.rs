//! One hosted plugin that joins the Plugin Host layers.
//!
//! `HostedPlugin` owns one processor, a parameter set and one editor. It is the
//! object a project stores: the scan gives a `PluginInfo`, the loader layer
//! gives a `PluginProcessor`, and this type keeps the state and the window
//! together. The reference keeps the same set on `TBaseAudioPlugin` (1960 B,
//! 119 slots): the editor subclass, the parameter list and the state stream.
//!
//! See `07-plugin-host.md` section 8.

use rustdaw_engine::AudioBlock;

use crate::gui::{EditorHost, EditorSize, PluginEditor};
use crate::param::ParamSet;
use crate::process::{PluginProcessor, ProcessContext};
use crate::scan::PluginInfo;
use crate::state::PluginState;
use crate::PluginError;

/// One plugin instance owned by the host.
pub struct HostedPlugin {
    info: PluginInfo,
    processor: Box<dyn PluginProcessor>,
    params: ParamSet,
    editor: Option<PluginEditor>,
}

impl HostedPlugin {
    /// Build an instance from a scan result, a loaded processor and its
    /// parameter set.
    pub fn new<P>(info: PluginInfo, processor: P, params: ParamSet) -> Self
    where
        P: PluginProcessor + 'static,
    {
        Self {
            info,
            processor: Box::new(processor),
            params,
            editor: None,
        }
    }

    /// The scan result.
    pub const fn info(&self) -> &PluginInfo {
        &self.info
    }

    /// The processor.
    pub fn processor(&self) -> &dyn PluginProcessor {
        self.processor.as_ref()
    }

    /// The parameter set.
    pub const fn params(&self) -> &ParamSet {
        &self.params
    }

    /// Process one block.
    pub fn process(
        &mut self,
        context: &ProcessContext,
        input: &AudioBlock,
        output: &mut AudioBlock,
    ) -> Result<(), PluginError> {
        self.processor.process(context, input, output)
    }

    /// Processing delay in samples.
    pub fn latency(&self) -> u32 {
        self.processor.latency()
    }

    /// Reset the processor state, for example on a transport jump.
    pub fn reset(&mut self) {
        self.processor.reset();
    }

    /// Save the plugin chunk. The chunk carries the plugin format.
    pub fn save(&mut self) -> Result<PluginState, PluginError> {
        Ok(PluginState::new(
            self.info.kind,
            self.processor.save_state()?,
        ))
    }

    /// Load a plugin chunk. It must come from the same format.
    pub fn load(&mut self, state: &PluginState) -> Result<(), PluginError> {
        if state.kind != self.info.kind {
            return Err(PluginError::BadState(format!(
                "{:?} state on a {:?} plugin",
                state.kind, self.info.kind
            )));
        }
        self.processor.load_state(&state.bytes)
    }

    /// Open the editor on a parent window. A second call reuses the open
    /// editor and is refused by its own attach check.
    pub fn open_editor(
        &mut self,
        host: &mut dyn EditorHost,
        parent: u64,
        size: EditorSize,
    ) -> Result<(), PluginError> {
        if self.editor.is_none() {
            self.editor = Some(PluginEditor::new(self.info.name.clone(), size));
        }
        let editor = self.editor.as_mut().expect("the editor was just set");
        editor.attach(host, parent)
    }

    /// Close the editor, when one is open.
    pub fn close_editor(&mut self, host: &mut dyn EditorHost) -> Result<(), PluginError> {
        match self.editor.as_mut() {
            Some(editor) => editor.detach(host),
            None => Err(PluginError::Editor("no editor".into())),
        }
    }

    /// The editor, when it was opened.
    pub fn editor(&self) -> Option<&PluginEditor> {
        self.editor.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::{EditorSize, EditorState};
    use crate::scan::PluginKind;

    #[derive(Default)]
    struct RecordingHost {
        opened: Vec<EditorSize>,
        closed: usize,
    }

    impl EditorHost for RecordingHost {
        fn editor_opened(&mut self, size: EditorSize) {
            self.opened.push(size);
        }

        fn editor_resized(&mut self, _size: EditorSize) {}

        fn editor_focus(&mut self, _focused: bool) {}

        fn editor_closed(&mut self) {
            self.closed += 1;
        }
    }

    /// A volume stage that saves its gain as four bytes.
    struct Volume {
        gain: f32,
    }

    impl PluginProcessor for Volume {
        fn process(
            &mut self,
            _context: &ProcessContext,
            input: &AudioBlock,
            output: &mut AudioBlock,
        ) -> Result<(), PluginError> {
            output.copy_from(input)?;
            output.scale(self.gain);
            Ok(())
        }

        fn latency(&self) -> u32 {
            4
        }

        fn save_state(&mut self) -> Result<Vec<u8>, PluginError> {
            Ok(self.gain.to_le_bytes().to_vec())
        }

        fn load_state(&mut self, bytes: &[u8]) -> Result<(), PluginError> {
            let bytes: [u8; 4] = bytes
                .try_into()
                .map_err(|_| PluginError::BadState("gain needs four bytes".into()))?;
            self.gain = f32::from_le_bytes(bytes);
            Ok(())
        }
    }

    fn info() -> PluginInfo {
        PluginInfo {
            path: "plugins/volume.vst3".into(),
            kind: PluginKind::Vst3,
            name: "Volume".into(),
            entry: None,
        }
    }

    fn block(value: f32) -> AudioBlock {
        AudioBlock::filled(1, 4, value).unwrap()
    }

    fn context() -> ProcessContext {
        ProcessContext::new(48_000, 4, 0)
    }

    #[test]
    fn instance_processes_and_saves_its_gain() {
        let mut plugin = HostedPlugin::new(info(), Volume { gain: 2.0 }, ParamSet::new());
        let mut output = AudioBlock::new(1, 4).unwrap();
        plugin
            .process(&context(), &block(0.25), &mut output)
            .unwrap();
        assert_eq!(output.channel(0), &[0.5; 4]);
        assert_eq!(plugin.latency(), 4);

        let state = plugin.save().unwrap();
        assert_eq!(state.kind, PluginKind::Vst3);
        assert_eq!(state.bytes, 2.0f32.to_le_bytes());

        let mut restored = HostedPlugin::new(info(), Volume { gain: 1.0 }, ParamSet::new());
        restored.load(&state).unwrap();
        restored
            .process(&context(), &block(0.25), &mut output)
            .unwrap();
        assert_eq!(output.channel(0), &[0.5; 4]);
    }

    #[test]
    fn load_checks_the_format() {
        let mut plugin = HostedPlugin::new(info(), Volume { gain: 1.0 }, ParamSet::new());
        let other = PluginState::new(PluginKind::Clap, vec![0, 0, 128, 63]);
        assert!(matches!(plugin.load(&other), Err(PluginError::BadState(_))));
    }

    #[test]
    fn instance_opens_and_closes_its_editor() {
        let mut host = RecordingHost::default();
        let mut plugin = HostedPlugin::new(info(), Volume { gain: 1.0 }, ParamSet::new());
        assert!(plugin.params().is_empty());
        let size = EditorSize::new(320, 240).unwrap();
        assert!(plugin.editor().is_none());
        plugin.open_editor(&mut host, 9, size).unwrap();
        assert_eq!(plugin.editor().unwrap().state(), EditorState::Attached);
        assert_eq!(host.opened, vec![size]);
        assert!(plugin.open_editor(&mut host, 10, size).is_err());
        plugin.close_editor(&mut host).unwrap();
        assert_eq!(plugin.editor().unwrap().state(), EditorState::Closed);
        assert_eq!(host.closed, 1);
        assert!(plugin.close_editor(&mut host).is_err());
    }
}
