//! Out-of-process plugin hosting over the IPC bridge.
//!
//! The reference keeps a plugin bridge in unit `IPC.Bridge`. The engine imports
//! `CreateProcessW`, `CreateFileMappingW`, `OpenFileMappingW` and `CreateEventW`
//! from `kernel32.dll`, so a bridged plugin runs in a second process and talks
//! over shared memory plus events.
//!
//! | Class | Size | Slots | Role |
//! |-------|------|-------|------|
//! | `TBridge` | 216 | 8 | bridge owner |
//! | `TBridgeShare` | 56 | 10 | one shared region |
//! | `TBridgeMessageShare` | 120 | 14 | message ring |
//! | `TBridgePingShare` | 120 | 14 | liveness ring |
//! | `TBridgeDataShare` | 64 | 10 | bulk data region |
//! | `TBridgeMessage` | 56 | 0 | one message |
//! | `TBridgeShareThread` | 88 | 5 | base thread |
//! | `TBridgeReaderThread` | 96 | 5 | reader |
//! | `TBridgePingThread` | 96 | 5 | heartbeat |
//! | `TBridgeProcessingThread` | 120 | 5 | request worker |
//! | `TBridgeProcessingJob` | 32 | 0 | queued job |
//! | `TWaitingThreadInfo` | 64 | 0 | waiter record |
//!
//! `TBridge` slot 0 at 0x893D40 dispatches one message: it loads the callback
//! at `[self + 0x18]` and the context at `[self + 0x20]`, then calls the
//! callback with the context and three arguments. The bridge is therefore a
//! callback dispatcher with a fixed message shape. `ILBridgeIntf` keeps a
//! `TBridgeLoaderQueueItem`, the load queue for bridged plugins. The strings
//! `-wrapper` and `fruity wrapper` name the wrapper process.
//!
//! See `07-plugin-host.md` section 6.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::Duration;

use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::process::{PluginProcessor, ProcessContext};
use crate::PluginError;

/// How a plugin process is hosted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SandboxMode {
    /// Load the module in the host process.
    InProcess,
    /// Load the module in a wrapper process over the bridge.
    SharedMemory,
}

/// Limits and timings for one sandbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SandboxPolicy {
    /// Hosting mode.
    pub mode: SandboxMode,
    /// Expected heartbeat period in milliseconds.
    pub heartbeat_ms: u32,
    /// Time without a heartbeat before the bridge counts as dead.
    pub timeout_ms: u32,
    /// Restarts allowed before the sandbox fails.
    pub max_restarts: u32,
}

impl SandboxPolicy {
    /// Build a policy with a 500 ms heartbeat, a 2 s timeout and 3 restarts.
    pub const fn new(mode: SandboxMode) -> Self {
        Self {
            mode,
            heartbeat_ms: 500,
            timeout_ms: 2_000,
            max_restarts: 3,
        }
    }

    /// Replace the heartbeat period and the timeout.
    pub const fn with_timeouts(mut self, heartbeat_ms: u32, timeout_ms: u32) -> Self {
        self.heartbeat_ms = heartbeat_ms;
        self.timeout_ms = timeout_ms;
        self
    }

    /// Replace the restart limit.
    pub const fn with_restarts(mut self, max_restarts: u32) -> Self {
        self.max_restarts = max_restarts;
        self
    }

    /// True when the plugin runs over the bridge.
    pub const fn uses_bridge(self) -> bool {
        matches!(self.mode, SandboxMode::SharedMemory)
    }
}

impl Default for SandboxPolicy {
    fn default() -> Self {
        Self::new(SandboxMode::InProcess)
    }
}

/// Kind of one bridge message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BridgeKind {
    /// One audio block.
    Process,
    /// A parameter change.
    Param,
    /// A state save or load.
    State,
    /// An editor command.
    Gui,
    /// A liveness ping.
    Ping,
    /// A stop request.
    Shutdown,
}

impl BridgeKind {
    /// True for ping and shutdown.
    pub const fn is_control(self) -> bool {
        matches!(self, Self::Ping | Self::Shutdown)
    }
}

/// One bridge message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BridgeMessage {
    /// Message kind.
    pub kind: BridgeKind,
    /// Request number, echoed in the reply.
    pub request: u32,
    /// Payload length in bytes.
    pub payload: u32,
}

impl BridgeMessage {
    /// Largest payload one message carries: 1 MiB.
    pub const MAX_PAYLOAD: u32 = 1 << 20;

    /// Build a message.
    pub const fn new(kind: BridgeKind, request: u32, payload: u32) -> Self {
        Self {
            kind,
            request,
            payload,
        }
    }

    /// Check the payload. A shutdown carries no payload.
    pub fn validate(self) -> Result<(), PluginError> {
        if self.payload > Self::MAX_PAYLOAD {
            return Err(PluginError::Sandbox(format!(
                "payload {} is larger than {}",
                self.payload,
                Self::MAX_PAYLOAD
            )));
        }
        if matches!(self.kind, BridgeKind::Shutdown) && self.payload != 0 {
            return Err(PluginError::Sandbox("shutdown carries no payload".into()));
        }
        Ok(())
    }
}

/// A fixed ring for bridge messages. A full ring drops the oldest message and
/// counts the drop, because the shared region cannot grow.
#[derive(Debug)]
pub struct BridgeChannel {
    capacity: usize,
    messages: VecDeque<BridgeMessage>,
    dropped: u64,
}

impl BridgeChannel {
    /// Build a ring with `capacity` slots.
    pub fn new(capacity: usize) -> Result<Self, PluginError> {
        if capacity == 0 {
            return Err(PluginError::Sandbox("bridge capacity is zero".into()));
        }
        Ok(Self {
            capacity,
            messages: VecDeque::with_capacity(capacity),
            dropped: 0,
        })
    }

    /// Slot count.
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Queued messages.
    pub fn len(&self) -> usize {
        self.messages.len()
    }

    /// True when no message waits.
    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// Messages dropped because the ring was full.
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Queue one message. An invalid message is refused and does not drop.
    pub fn push(&mut self, message: BridgeMessage) -> Result<(), PluginError> {
        message.validate()?;
        if self.messages.len() == self.capacity {
            self.messages.pop_front();
            self.dropped += 1;
        }
        self.messages.push_back(message);
        Ok(())
    }

    /// Take the oldest message.
    pub fn pop(&mut self) -> Option<BridgeMessage> {
        self.messages.pop_front()
    }
}

/// Find the worker binary beside the host executable or from the
/// `RUSTDAW_PLUGIN_WORKER` environment variable.
pub fn worker_binary() -> Result<PathBuf, PluginError> {
    if let Some(path) = std::env::var_os("RUSTDAW_PLUGIN_WORKER") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
    }
    let name = format!("rustdaw-plugin-worker{}", std::env::consts::EXE_SUFFIX);
    if let Ok(executable) = std::env::current_exe() {
        if let Some(folder) = executable.parent() {
            let mut candidates = vec![folder.join(&name)];
            if let Some(parent) = folder.parent() {
                candidates.push(parent.join(&name));
            }
            candidates.push(folder.join("deps").join(&name));
            for candidate in candidates {
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }
    Err(PluginError::Sandbox(format!(
        "plugin worker `{name}` is not next to the host"
    )))
}

/// Lifecycle of one sandbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SandboxState {
    /// Not started.
    Stopped,
    /// The wrapper process is starting.
    Starting,
    /// The plugin answered the handshake.
    Running,
    /// The heartbeat stopped.
    TimedOut,
    /// The restart limit was reached.
    Failed,
}

/// One sandboxed plugin process.
#[derive(Clone, Debug)]
pub struct Sandbox {
    policy: SandboxPolicy,
    state: SandboxState,
    restarts: u32,
    last_heartbeat_ms: u64,
}

impl Sandbox {
    /// Build a stopped sandbox.
    pub const fn new(policy: SandboxPolicy) -> Self {
        Self {
            policy,
            state: SandboxState::Stopped,
            restarts: 0,
            last_heartbeat_ms: 0,
        }
    }

    /// The policy.
    pub const fn policy(&self) -> SandboxPolicy {
        self.policy
    }

    /// Current state.
    pub const fn state(&self) -> SandboxState {
        self.state
    }

    /// Restarts so far.
    pub const fn restarts(&self) -> u32 {
        self.restarts
    }

    /// True when the plugin runs over the bridge.
    pub const fn uses_bridge(&self) -> bool {
        self.policy.uses_bridge()
    }

    /// Start the wrapper. Only a stopped sandbox can start; a timed-out one
    /// must go through `restart`, so a restart is always counted.
    pub fn start(&mut self, now_ms: u64) -> Result<(), PluginError> {
        if self.state != SandboxState::Stopped {
            return Err(PluginError::Sandbox(format!(
                "cannot start from {:?}",
                self.state
            )));
        }
        self.state = SandboxState::Starting;
        self.last_heartbeat_ms = now_ms;
        Ok(())
    }

    /// The plugin answered the handshake.
    pub fn running(&mut self, now_ms: u64) -> Result<(), PluginError> {
        if self.state != SandboxState::Starting {
            return Err(PluginError::Sandbox(format!(
                "cannot run from {:?}",
                self.state
            )));
        }
        self.state = SandboxState::Running;
        self.last_heartbeat_ms = now_ms;
        Ok(())
    }

    /// True when the next heartbeat is due.
    pub fn heartbeat_due(&self, now_ms: u64) -> bool {
        self.state == SandboxState::Running
            && now_ms.saturating_sub(self.last_heartbeat_ms) >= u64::from(self.policy.heartbeat_ms)
    }

    /// Record one heartbeat. It is only valid while running.
    pub fn heartbeat(&mut self, now_ms: u64) -> Result<(), PluginError> {
        if self.state != SandboxState::Running {
            return Err(PluginError::Sandbox(format!(
                "heartbeat in {:?}",
                self.state
            )));
        }
        self.last_heartbeat_ms = now_ms;
        Ok(())
    }

    /// Check the heartbeat. A late heartbeat moves the sandbox to `TimedOut`.
    pub fn check(&mut self, now_ms: u64) -> Result<(), PluginError> {
        if self.state != SandboxState::Running {
            return Ok(());
        }
        if now_ms.saturating_sub(self.last_heartbeat_ms) >= u64::from(self.policy.timeout_ms) {
            self.state = SandboxState::TimedOut;
            return Err(PluginError::Sandbox(format!(
                "no heartbeat for {} ms",
                self.policy.timeout_ms
            )));
        }
        Ok(())
    }

    /// Restart a timed-out sandbox. The limit counts every restart.
    pub fn restart(&mut self, now_ms: u64) -> Result<(), PluginError> {
        if !matches!(self.state, SandboxState::TimedOut | SandboxState::Failed) {
            return Err(PluginError::Sandbox(format!(
                "cannot restart from {:?}",
                self.state
            )));
        }
        if self.restarts >= self.policy.max_restarts {
            self.state = SandboxState::Failed;
            return Err(PluginError::Sandbox("restart limit reached".into()));
        }
        self.restarts += 1;
        self.state = SandboxState::Starting;
        self.last_heartbeat_ms = now_ms;
        Ok(())
    }

    /// Stop the sandbox and count it as healthy again.
    pub fn stop(&mut self) {
        self.state = SandboxState::Stopped;
        self.last_heartbeat_ms = 0;
    }
}

/// A VST3 effect hosted in a child process.
///
/// The parent sends one planar block and waits for the processed block over
/// pipes. A plugin that crashes during load or process ends only the worker;
/// the host gets an error, clears the block and can keep the audio device
/// open. The round trip runs synchronously, so the first version accepts the
/// callback stall of an IPC round trip to gain crash isolation.
pub struct SandboxedVst3 {
    path: PathBuf,
    child: Arc<Mutex<Child>>,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    frames: usize,
    channels: usize,
    latency: u32,
    tail: u32,
    timeout: Duration,
    failed: Option<String>,
    sandbox: Sandbox,
    scratch: Vec<u8>,
    read_bytes: Vec<u8>,
}

impl SandboxedVst3 {
    /// Start a worker and load the plugin inside it.
    pub fn spawn(
        path: impl Into<PathBuf>,
        sample_rate: u32,
        frames: usize,
        channels: usize,
        policy: SandboxPolicy,
    ) -> Result<Self, PluginError> {
        if !policy.uses_bridge() {
            return Err(PluginError::Sandbox(
                "sandboxed VST3 requires shared-memory bridge mode".into(),
            ));
        }
        if frames == 0 || channels == 0 {
            return Err(PluginError::Sandbox("empty block shape".into()));
        }
        let path = path.into();
        let worker = worker_binary()?;
        let mut child = Command::new(worker)
            .arg("host")
            .arg(&path)
            .arg(sample_rate.to_string())
            .arg(frames.to_string())
            .arg(channels.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| PluginError::Sandbox(format!("worker spawn: {error}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| PluginError::Sandbox("worker has no stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| PluginError::Sandbox("worker has no stdout".into()))?;
        let child = Arc::new(Mutex::new(child));
        let timeout = Duration::from_millis(u64::from(policy.timeout_ms));
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let mut stdout = BufReader::new(stdout);
            let mut line = String::new();
            let result = stdout.read_line(&mut line);
            let _ = sender.send((stdout, result, line));
        });
        let (stdout, read_result, line) =
            match receiver.recv_timeout(timeout.max(Duration::from_secs(10))) {
                Ok(value) => value,
                Err(_) => {
                    kill_child(&child);
                    return Err(PluginError::Sandbox(format!(
                        "worker did not load {} within {} ms",
                        path.display(),
                        timeout.max(Duration::from_secs(10)).as_millis()
                    )));
                }
            };
        if let Err(error) = read_result {
            kill_child(&child);
            return Err(PluginError::Sandbox(format!("worker handshake: {error}")));
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() != 3 || parts[0] != "READY" {
            kill_child(&child);
            return Err(PluginError::Sandbox(format!(
                "worker did not load {}: {}",
                path.display(),
                line.trim()
            )));
        }
        let latency = parts[1]
            .parse()
            .map_err(|_| PluginError::Sandbox("bad worker latency".into()))?;
        let tail = parts[2]
            .parse()
            .map_err(|_| PluginError::Sandbox("bad worker tail".into()))?;
        let mut sandbox = Sandbox::new(policy);
        let now = now_ms();
        sandbox.start(now)?;
        sandbox.running(now)?;
        Ok(Self {
            path,
            child,
            stdin,
            stdout,
            frames,
            channels,
            latency,
            tail,
            timeout,
            failed: None,
            sandbox,
            scratch: Vec::with_capacity(frames * channels * 4 + 8),
            read_bytes: Vec::new(),
        })
    }

    /// Plugin path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Block shape.
    pub const fn shape(&self) -> (usize, usize) {
        (self.channels, self.frames)
    }

    /// Sandbox lifecycle.
    pub const fn sandbox(&self) -> &Sandbox {
        &self.sandbox
    }

    /// True after the worker crashed or broke the protocol.
    pub const fn failed(&self) -> bool {
        self.failed.is_some()
    }

    /// Run one planar block in the worker.
    pub fn process_block(
        &mut self,
        context: &ProcessContext,
        input: &AudioBlock,
        output: &mut AudioBlock,
    ) -> Result<(), PluginError> {
        if let Some(message) = &self.failed {
            output.clear();
            return Err(PluginError::Sandbox(message.clone()));
        }
        if context.frames != self.frames
            || input.channels() != self.channels
            || output.channels() != self.channels
            || input.frames() != self.frames
            || output.frames() != self.frames
        {
            return Err(PluginError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: input.channels(),
                actual_frames: context.frames,
            });
        }
        let result = self.round_trip(input, output);
        if let Err(error) = &result {
            self.failed = Some(error.to_string());
            output.clear();
        }
        result
    }

    fn round_trip(
        &mut self,
        input: &AudioBlock,
        output: &mut AudioBlock,
    ) -> Result<(), PluginError> {
        let samples = self
            .frames
            .checked_mul(self.channels)
            .and_then(|count| count.checked_mul(4))
            .ok_or_else(|| PluginError::Sandbox("block is too large".into()))?;
        self.scratch.clear();
        self.scratch.extend_from_slice(b"BLCK");
        self.scratch
            .extend_from_slice(&(samples as u32).to_le_bytes());
        for channel in 0..self.channels {
            for sample in input.channel(channel) {
                self.scratch.extend_from_slice(&sample.to_le_bytes());
            }
        }
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let watchdog = Arc::clone(&self.child);
        let timeout = self.timeout;
        let finished = Arc::clone(&done);
        let guard = std::thread::spawn(move || {
            let (lock, ready) = &*finished;
            let state = lock.lock().unwrap_or_else(|error| error.into_inner());
            let (state, _) = ready
                .wait_timeout(state, timeout)
                .unwrap_or_else(|error| error.into_inner());
            if !*state {
                kill_child(&watchdog);
            }
        });
        let result = (|| {
            self.stdin
                .write_all(&self.scratch)
                .and_then(|()| self.stdin.flush())
                .map_err(|error| PluginError::Sandbox(format!("worker write: {error}")))?;
            let mut header = [0_u8; 8];
            self.stdout
                .read_exact(&mut header)
                .map_err(|error| PluginError::Sandbox(format!("worker read header: {error}")))?;
            if &header[..4] != b"AOUT" {
                return Err(PluginError::Sandbox(
                    "worker replied with a bad header".into(),
                ));
            }
            let length = u32::from_le_bytes(header[4..8].try_into().expect("four bytes")) as usize;
            if length != samples {
                return Err(PluginError::Sandbox(format!(
                    "worker returned {length} bytes, expected {samples}"
                )));
            }
            self.read_bytes.resize(length, 0);
            self.stdout
                .read_exact(&mut self.read_bytes)
                .map_err(|error| PluginError::Sandbox(format!("worker read audio: {error}")))?;
            let frames = self.frames;
            for channel in 0..self.channels {
                let target = output.channel_mut(channel);
                for (frame, sample) in target.iter_mut().enumerate() {
                    let offset = (channel * frames + frame) * 4;
                    *sample = f32::from_le_bytes(
                        self.read_bytes[offset..offset + 4]
                            .try_into()
                            .expect("four bytes"),
                    );
                }
            }
            Ok(())
        })();
        let (lock, ready) = &*done;
        *lock.lock().unwrap_or_else(|error| error.into_inner()) = true;
        ready.notify_one();
        let _ = guard.join();
        result.map_err(|error: PluginError| {
            PluginError::Sandbox(format!(
                "worker block failed within {} ms: {error}",
                self.timeout.as_millis()
            ))
        })
    }
}

fn kill_child(child: &Arc<Mutex<Child>>) {
    if let Ok(mut child) = child.lock() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for SandboxedVst3 {
    fn drop(&mut self) {
        kill_child(&self.child);
    }
}

impl PluginProcessor for SandboxedVst3 {
    fn process(
        &mut self,
        context: &ProcessContext,
        input: &AudioBlock,
        output: &mut AudioBlock,
    ) -> Result<(), PluginError> {
        self.process_block(context, input, output)
    }

    fn latency(&self) -> u32 {
        self.latency
    }

    fn tail(&self) -> u32 {
        self.tail
    }
}

impl Processor for SandboxedVst3 {
    fn process(
        &mut self,
        context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        if inputs.len() != 1 {
            return Err(EngineError::InputCount {
                expected: 1,
                actual: inputs.len(),
            });
        }
        let context = ProcessContext {
            sample_rate: context.sample_rate,
            frames: context.frames,
            start_sample: context.start_sample,
            playing: true,
            tempo: 120.0,
        };
        self.process_block(&context, &inputs[0], output)
            .map_err(|error| EngineError::Processor(error.to_string()))
    }

    fn latency(&self) -> u32 {
        self.latency
    }

    fn name(&self) -> &str {
        "sandboxed-vst3"
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> SandboxPolicy {
        SandboxPolicy::new(SandboxMode::SharedMemory).with_timeouts(100, 400)
    }

    #[test]
    fn sandbox_runs_the_lifecycle() {
        let mut sandbox = Sandbox::new(policy());
        assert_eq!(sandbox.state(), SandboxState::Stopped);
        assert!(sandbox.uses_bridge());
        sandbox.start(0).unwrap();
        assert_eq!(sandbox.state(), SandboxState::Starting);
        sandbox.running(0).unwrap();
        assert!(!sandbox.heartbeat_due(50));
        assert!(sandbox.heartbeat_due(100));
        sandbox.heartbeat(100).unwrap();
        assert!(!sandbox.heartbeat_due(150));
        assert_eq!(sandbox.check(450), Ok(()));
        sandbox.stop();
        assert_eq!(sandbox.state(), SandboxState::Stopped);
    }

    #[test]
    fn a_late_heartbeat_times_the_bridge_out() {
        let mut sandbox = Sandbox::new(policy());
        sandbox.start(0).unwrap();
        sandbox.running(0).unwrap();
        assert!(matches!(sandbox.check(400), Err(PluginError::Sandbox(_))));
        assert_eq!(sandbox.state(), SandboxState::TimedOut);
        assert!(sandbox.heartbeat(401).is_err());
        assert!(sandbox.start(401).is_err());
        assert!(sandbox.check(500).is_ok());
        sandbox.restart(500).unwrap();
        assert_eq!(sandbox.restarts(), 1);
    }

    #[test]
    fn restart_stops_at_the_limit() {
        let mut sandbox = Sandbox::new(policy().with_restarts(1));
        sandbox.start(0).unwrap();
        sandbox.running(0).unwrap();
        sandbox.check(400).unwrap_err();
        sandbox.restart(500).unwrap();
        assert_eq!(sandbox.restarts(), 1);
        assert_eq!(sandbox.state(), SandboxState::Starting);
        sandbox.running(500).unwrap();
        sandbox.check(900).unwrap_err();
        assert!(sandbox.restart(1000).is_err());
        assert_eq!(sandbox.state(), SandboxState::Failed);
        assert_eq!(sandbox.restarts(), 1);
    }

    #[test]
    fn lifecycle_refuses_out_of_order_calls() {
        let mut sandbox = Sandbox::new(policy());
        assert!(sandbox.restart(0).is_err());
        sandbox.start(0).unwrap();
        assert!(sandbox.start(1).is_err());
        sandbox.running(2).unwrap();
        assert!(sandbox.running(3).is_err());
    }

    #[test]
    fn messages_are_checked() {
        assert_eq!(
            BridgeMessage::new(BridgeKind::Process, 1, BridgeMessage::MAX_PAYLOAD + 1).validate(),
            Err(PluginError::Sandbox(format!(
                "payload {} is larger than {}",
                BridgeMessage::MAX_PAYLOAD + 1,
                BridgeMessage::MAX_PAYLOAD
            )))
        );
        assert!(BridgeMessage::new(BridgeKind::Shutdown, 2, 4)
            .validate()
            .is_err());
        assert!(BridgeMessage::new(BridgeKind::Shutdown, 2, 0)
            .validate()
            .is_ok());
        assert!(BridgeKind::Ping.is_control());
        assert!(!BridgeKind::Process.is_control());
    }

    #[test]
    fn a_full_ring_drops_the_oldest_message() {
        let mut channel = BridgeChannel::new(2).unwrap();
        assert!(BridgeChannel::new(0).is_err());
        channel
            .push(BridgeMessage::new(BridgeKind::Ping, 1, 0))
            .unwrap();
        channel
            .push(BridgeMessage::new(BridgeKind::Param, 2, 8))
            .unwrap();
        channel
            .push(BridgeMessage::new(BridgeKind::State, 3, 16))
            .unwrap();
        assert_eq!(channel.len(), 2);
        assert_eq!(channel.dropped(), 1);
        assert_eq!(channel.pop().unwrap().request, 2);
        assert_eq!(channel.pop().unwrap().request, 3);
        assert!(channel.pop().is_none());
    }

    #[test]
    fn a_bad_message_is_refused_without_a_drop() {
        let mut channel = BridgeChannel::new(1).unwrap();
        channel
            .push(BridgeMessage::new(BridgeKind::Ping, 1, 0))
            .unwrap();
        assert!(channel
            .push(BridgeMessage::new(
                BridgeKind::Process,
                2,
                BridgeMessage::MAX_PAYLOAD + 1
            ))
            .is_err());
        assert_eq!(channel.len(), 1);
        assert_eq!(channel.dropped(), 0);
    }
}
