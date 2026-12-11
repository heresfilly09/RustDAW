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
