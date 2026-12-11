//! A patchbay-style signal routing matrix.
//!
//! The voice carries a 0x30-byte route record at `+0x2B0`; `TChannel` owns the
//! channel route. The reference route record has no recovered port list, so
//! this module models the flexible matrix as explicit input-to-output
//! connections, independent of the aux sends in `sends.rs`.
//!
//! A connection has an input port, an output port and a linear gain. Many
//! connections can feed one output; the output sums them in connection order.
//! The matrix works on fixed planar blocks, so the render path does not
//! allocate.

use rustdaw_engine::{AudioBlock, EngineError};

/// One connection from an input port to an output port.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Connection {
    /// Source input port.
    pub input: usize,
    /// Destination output port.
    pub output: usize,
    /// Linear gain, `-1.0..=1.0`.
    pub gain: f32,
}

/// A signal routing error.
#[derive(Debug, Clone, PartialEq)]
pub enum RoutingError {
    /// An input or output port is outside the matrix.
    InvalidPort {
        /// Port role: `input` or `output`.
        side: &'static str,
        /// Rejected index.
        index: usize,
        /// Port count.
        count: usize,
    },
    /// An output gain is not finite or outside `-1.0..=1.0`.
    InvalidGain(f32),
    /// Two blocks do not have the same shape.
    Shape {
        /// Expected channels.
        expected_channels: usize,
        /// Expected frames.
        expected_frames: usize,
        /// Actual channels.
        actual_channels: usize,
        /// Actual frames.
        actual_frames: usize,
    },
    /// The input or output slice has the wrong port count.
    PortCount {
        /// Port role: `input` or `output`.
        side: &'static str,
        /// Expected count.
        expected: usize,
        /// Actual count.
        actual: usize,
    },
}

impl core::fmt::Display for RoutingError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidPort { side, index, count } => {
                write!(f, "invalid {side} port {index} of {count}")
            }
            Self::InvalidGain(gain) => write!(f, "invalid routing gain {gain}"),
            Self::Shape {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            } => write!(
                f,
                "block shape {actual_channels}x{actual_frames} does not match {expected_channels}x{expected_frames}"
            ),
            Self::PortCount {
                side,
                expected,
                actual,
            } => write!(f, "{side} count {actual} does not match {expected}"),
        }
    }
}

impl std::error::Error for RoutingError {}

impl From<EngineError> for RoutingError {
    fn from(error: EngineError) -> Self {
        match error {
            EngineError::ShapeMismatch {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            } => Self::Shape {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            },
            _ => Self::InvalidGain(f32::NAN),
        }
    }
}

/// A fixed patchbay with input and output blocks.
pub struct RoutingMatrix {
    inputs: usize,
    outputs: usize,
    connections: Vec<Connection>,
}

impl RoutingMatrix {
    /// Build an empty matrix.
    pub fn new(inputs: usize, outputs: usize) -> Result<Self, RoutingError> {
        if inputs == 0 {
            return Err(RoutingError::InvalidPort {
                side: "input",
                index: 0,
                count: 0,
            });
        }
        if outputs == 0 {
            return Err(RoutingError::InvalidPort {
                side: "output",
                index: 0,
                count: 0,
            });
        }
        Ok(Self {
            inputs,
            outputs,
            connections: Vec::new(),
        })
    }

    /// Input port count.
    pub const fn inputs(&self) -> usize {
        self.inputs
    }

    /// Output port count.
    pub const fn outputs(&self) -> usize {
        self.outputs
    }

    /// True when the matrix has no connection.
    pub fn is_empty(&self) -> bool {
        self.connections.is_empty()
    }

    /// The connections in insertion order.
    pub fn connections(&self) -> &[Connection] {
        &self.connections
    }

    /// Add a connection and return its index.
    pub fn connect(
        &mut self,
        input: usize,
        output: usize,
        gain: f32,
    ) -> Result<usize, RoutingError> {
        self.check_input(input)?;
        self.check_output(output)?;
        if !gain.is_finite() || !(-1.0..=1.0).contains(&gain) {
            return Err(RoutingError::InvalidGain(gain));
        }
        let index = self.connections.len();
        self.connections.push(Connection {
            input,
            output,
            gain,
        });
        Ok(index)
    }

    /// Change the gain of one connection.
    pub fn set_gain(&mut self, index: usize, gain: f32) -> Result<(), RoutingError> {
        if !gain.is_finite() || !(-1.0..=1.0).contains(&gain) {
            return Err(RoutingError::InvalidGain(gain));
        }
        let count = self.connections.len();
        let connection = self
            .connections
            .get_mut(index)
            .ok_or(RoutingError::InvalidPort {
                side: "connection",
                index,
                count,
            })?;
        connection.gain = gain;
        Ok(())
    }

    /// Remove one connection.
    ///
    /// Indices are positional: every later connection moves down one slot.
    /// Re-read [`Self::connections`] before using an index stored earlier.
    pub fn disconnect(&mut self, index: usize) -> Option<Connection> {
        if index < self.connections.len() {
            Some(self.connections.remove(index))
        } else {
            None
        }
    }

    /// Remove every connection.
    pub fn clear(&mut self) {
        self.connections.clear();
    }

    /// Render every output. Outputs are cleared first, then each connection
    /// adds its scaled source. Input blocks are never modified.
    pub fn process(
        &self,
        inputs: &[AudioBlock],
        outputs: &mut [AudioBlock],
    ) -> Result<(), RoutingError> {
        if inputs.len() != self.inputs {
            return Err(RoutingError::PortCount {
                side: "input",
                expected: self.inputs,
                actual: inputs.len(),
            });
        }
        if outputs.len() != self.outputs {
            return Err(RoutingError::PortCount {
                side: "output",
                expected: self.outputs,
                actual: outputs.len(),
            });
        }
        let channels = inputs[0].channels();
        let frames = inputs[0].frames();
        for input in inputs.iter().chain(outputs.iter()) {
            if input.channels() != channels || input.frames() != frames {
                return Err(RoutingError::Shape {
                    expected_channels: channels,
                    expected_frames: frames,
                    actual_channels: input.channels(),
                    actual_frames: input.frames(),
                });
            }
        }
        for output in outputs.iter_mut() {
            output.clear();
        }
        for connection in &self.connections {
            outputs[connection.output].add_scaled(&inputs[connection.input], connection.gain)?;
        }
        Ok(())
    }

    fn check_input(&self, index: usize) -> Result<(), RoutingError> {
        if index >= self.inputs {
            return Err(RoutingError::InvalidPort {
                side: "input",
                index,
                count: self.inputs,
            });
        }
        Ok(())
    }

    fn check_output(&self, index: usize) -> Result<(), RoutingError> {
        if index >= self.outputs {
            return Err(RoutingError::InvalidPort {
                side: "output",
                index,
                count: self.outputs,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAMES: usize = 8;

    fn block(value: f32) -> AudioBlock {
        AudioBlock::filled(2, FRAMES, value).unwrap()
    }

    fn blocks(values: &[f32]) -> Vec<AudioBlock> {
        values.iter().map(|value| block(*value)).collect()
    }

    #[test]
    fn one_input_splits_to_two_outputs() {
        let mut matrix = RoutingMatrix::new(1, 2).unwrap();
        matrix.connect(0, 0, 1.0).unwrap();
        matrix.connect(0, 1, 0.5).unwrap();
        let inputs = blocks(&[1.0]);
        let mut outputs = blocks(&[9.0, 9.0]);
        matrix.process(&inputs, &mut outputs).unwrap();
        assert_eq!(outputs[0].channel(0), &[1.0; FRAMES]);
        assert_eq!(outputs[1].channel(0), &[0.5; FRAMES]);
    }

    #[test]
    fn two_inputs_sum_into_one_output_with_gain() {
        let mut matrix = RoutingMatrix::new(2, 1).unwrap();
        matrix.connect(0, 0, 0.5).unwrap();
        matrix.connect(1, 0, -0.25).unwrap();
        let inputs = blocks(&[1.0, 2.0]);
        let mut outputs = blocks(&[0.0]);
        matrix.process(&inputs, &mut outputs).unwrap();
        assert_eq!(outputs[0].channel(0), &[0.0; FRAMES]);
        matrix.set_gain(1, 0.25).unwrap();
        matrix.process(&inputs, &mut outputs).unwrap();
        assert_eq!(outputs[0].channel(0), &[1.0; FRAMES]);
    }

    #[test]
    fn disconnect_and_clear_remove_connections() {
        let mut matrix = RoutingMatrix::new(1, 1).unwrap();
        matrix.connect(0, 0, 1.0).unwrap();
        assert!(!matrix.is_empty());
        let removed = matrix.disconnect(0).unwrap();
        assert_eq!(removed.input, 0);
        assert!(matrix.is_empty());
        matrix.connect(0, 0, 1.0).unwrap();
        matrix.clear();
        assert!(matrix.is_empty());
    }

    #[test]
    fn invalid_ports_and_gains_are_refused() {
        let mut matrix = RoutingMatrix::new(2, 2).unwrap();
        assert!(matrix.connect(2, 0, 1.0).is_err());
        assert!(matrix.connect(0, 2, 1.0).is_err());
        assert!(matrix.connect(0, 0, 2.0).is_err());
        assert!(matrix.connect(0, 0, f32::NAN).is_err());
        assert!(RoutingMatrix::new(0, 1).is_err());
        assert!(RoutingMatrix::new(1, 0).is_err());
        assert!(matrix.set_gain(0, 0.5).is_err());
    }

    #[test]
    fn port_counts_and_shapes_are_checked_before_output_clear() {
        let mut matrix = RoutingMatrix::new(1, 1).unwrap();
        matrix.connect(0, 0, 1.0).unwrap();
        let mut outputs = blocks(&[7.0]);
        assert!(matrix.process(&[], &mut outputs).is_err());
        assert_eq!(outputs[0].channel(0)[0], 7.0);
        let wrong = AudioBlock::new(1, FRAMES).unwrap();
        assert!(matrix.process(&[wrong], &mut outputs).is_err());
        assert_eq!(outputs[0].channel(0)[0], 7.0);
    }
}
