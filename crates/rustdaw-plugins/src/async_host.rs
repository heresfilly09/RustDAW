//! Non-blocking VST3 sandbox.
//!
//! The child process is started immediately, but the module load and the
//! handshake run on a worker thread. The audio callback sends a block into a
//! bounded queue with `try_send`, then copies any finished block that is
//! already waiting. It never waits for the child.
//!
//! The bridge adds one block of latency because the first request has no
//! result yet. `latency()` reports that block plus the plugin latency so the
//! engine PDC can align the insert.
//!
//! A child that hangs stops producing results. The parent kills it after the
//! policy timeout and reports a sandbox error; the host callback keeps its
//! deadline.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::process::{PluginProcessor, ProcessContext};
use crate::sandbox::{worker_binary, SandboxPolicy};
use crate::PluginError;

struct Request {
    data: Box<[f32]>,
}

struct Response {
    data: Box<[f32]>,
}

struct Shared {
    ready: AtomicBool,
    failed: Mutex<Option<String>>,
    latency: AtomicU32,
    tail: AtomicU32,
    dropped: AtomicU64,
    completed: AtomicU64,
}

impl Shared {
    fn fail(&self, message: impl Into<String>) {
        let mut failed = self
            .failed
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if failed.is_none() {
            *failed = Some(message.into());
        }
    }

    fn error(&self) -> Option<String> {
        self.failed
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

/// A VST3 effect hosted in a child process with a bounded, non-blocking
/// request queue.
pub struct AsyncSandboxedVst3 {
    path: PathBuf,
    child: Arc<Mutex<Child>>,
    sender: Option<SyncSender<Request>>,
    responses: Option<Receiver<Response>>,
    thread: Option<std::thread::JoinHandle<()>>,
    shared: Arc<Shared>,
    frames: usize,
    channels: usize,
    policy: SandboxPolicy,
    free: Vec<Box<[f32]>>,
    requests: u64,
    last_response: Instant,
    was_ready: bool,
}

impl AsyncSandboxedVst3 {
    /// Start the child and return before the module loads. The worker thread
    /// loads the plugin and answers `READY` when it can process blocks.
    pub fn spawn(
        path: impl Into<PathBuf>,
        sample_rate: u32,
        frames: usize,
        channels: usize,
        policy: SandboxPolicy,
    ) -> Result<Self, PluginError> {
        if !policy.uses_bridge() {
            return Err(PluginError::Sandbox(
                "async VST3 host requires shared-memory bridge mode".into(),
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
        let shared = Arc::new(Shared {
            ready: AtomicBool::new(false),
            failed: Mutex::new(None),
            latency: AtomicU32::new(frames as u32),
            tail: AtomicU32::new(0),
            dropped: AtomicU64::new(0),
            completed: AtomicU64::new(0),
        });
        let samples = frames
            .checked_mul(channels)
            .ok_or_else(|| PluginError::Sandbox("block is too large".into()))?;
        let (sender, requests) = mpsc::sync_channel(policy.max_restarts.max(1) as usize + 2);
        let (responses, receiver) = mpsc::sync_channel(2);
        let thread_shared = Arc::clone(&shared);
        let thread_path = path.clone();
        let thread = std::thread::spawn(move || {
            run_worker(
                &thread_path,
                frames,
                channels,
                samples,
                stdin,
                stdout,
                requests,
                responses,
                thread_shared,
            );
        });
        Ok(Self {
            path,
            child,
            sender: Some(sender),
            responses: Some(receiver),
            thread: Some(thread),
            shared,
            frames,
            channels,
            policy,
            free: (0..3)
                .map(|_| vec![0.0_f32; samples].into_boxed_slice())
                .collect(),
            requests: 0,
            last_response: Instant::now(),
            was_ready: false,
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

    /// True after the module answered the handshake.
    pub fn is_ready(&self) -> bool {
        self.shared.ready.load(Ordering::Acquire)
    }

    /// True after the worker crashed, broke the protocol or timed out.
    pub fn failed(&self) -> bool {
        self.shared.error().is_some()
    }

    /// Blocks dropped because the queue was full or no buffer was free.
    pub fn dropped_blocks(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }

    /// Blocks the worker completed.
    pub fn completed_blocks(&self) -> u64 {
        self.shared.completed.load(Ordering::Relaxed)
    }

    /// Sandbox policy.
    pub const fn policy(&self) -> SandboxPolicy {
        self.policy
    }

    /// Run one block without waiting for the child.
    ///
    /// A result that is already finished is copied to `output`; otherwise the
    /// output is silent. After the policy timeout with no result the child is
    /// killed and the call returns an error.
    pub fn process_block(
        &mut self,
        context: &ProcessContext,
        input: &AudioBlock,
        output: &mut AudioBlock,
    ) -> Result<(), PluginError> {
        output.clear();
        if let Some(error) = self.shared.error() {
            return Err(PluginError::Sandbox(error));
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
        if self.is_ready() && !self.was_ready {
            self.was_ready = true;
            self.last_response = Instant::now();
        }
        if self.requests > 0
            && !self.is_ready()
            && self.last_response.elapsed() >= Duration::from_secs(10)
        {
            self.fail_and_kill(format!(
                "worker did not load {} within 10 s",
                self.path.display()
            ));
            return Err(PluginError::Sandbox(
                self.shared.error().unwrap_or_default(),
            ));
        }
        if self.is_ready()
            && self.requests > 0
            && self.last_response.elapsed()
                >= Duration::from_millis(u64::from(self.policy.timeout_ms))
        {
            self.fail_and_kill(format!(
                "worker stopped answering for {} ms",
                self.policy.timeout_ms
            ));
            return Err(PluginError::Sandbox(
                self.shared.error().unwrap_or_default(),
            ));
        }

        let mut newest = None;
        let Some(responses) = self.responses.as_ref() else {
            return Err(PluginError::Sandbox(
                "worker response channel closed".into(),
            ));
        };
        loop {
            match responses.try_recv() {
                Ok(response) => {
                    self.last_response = Instant::now();
                    if let Some(old) = newest.replace(response.data) {
                        self.free.push(old);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.fail_and_kill("worker response channel closed".into());
                    return Err(PluginError::Sandbox(
                        self.shared.error().unwrap_or_default(),
                    ));
                }
            }
        }
        if let Some(data) = newest {
            for channel in 0..self.channels {
                let target = output.channel_mut(channel);
                let base = channel * self.frames;
                for (frame, sample) in target.iter_mut().enumerate() {
                    *sample = data[base + frame];
                }
            }
            self.free.push(data);
        }

        let Some(buffer) = self.free.pop() else {
            self.shared.dropped.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        };
        let mut buffer = buffer;
        for channel in 0..self.channels {
            let base = channel * self.frames;
            buffer[base..base + self.frames].copy_from_slice(input.channel(channel));
        }
        let request = Request { data: buffer };
        match self.sender.as_ref() {
            Some(sender) => match sender.try_send(request) {
                Ok(()) => self.requests = self.requests.saturating_add(1),
                Err(_) => {
                    self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                }
            },
            None => {
                self.shared.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(())
    }

    fn fail_and_kill(&self, message: String) {
        self.shared.fail(message);
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_worker(
    path: &Path,
    frames: usize,
    channels: usize,
    samples: usize,
    stdin: ChildStdin,
    stdout: ChildStdout,
    requests: Receiver<Request>,
    responses: SyncSender<Response>,
    shared: Arc<Shared>,
) {
    let mut stdout = BufReader::new(stdout);
    let mut line = String::new();
    if let Err(error) = stdout.read_line(&mut line) {
        shared.fail(format!("worker handshake: {error}"));
        return;
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() != 3 || parts[0] != "READY" {
        shared.fail(format!(
            "worker did not load {}: {}",
            path.display(),
            line.trim()
        ));
        return;
    }
    let Ok(latency) = parts[1].parse::<u32>() else {
        shared.fail("bad worker latency");
        return;
    };
    let Ok(tail) = parts[2].parse::<u32>() else {
        shared.fail("bad worker tail");
        return;
    };
    shared
        .latency
        .store(latency.saturating_add(frames as u32), Ordering::Release);
    shared.tail.store(tail, Ordering::Release);
    shared.ready.store(true, Ordering::Release);
    let mut stdin = stdin;
    let mut input = match AudioBlock::new(channels, frames) {
        Ok(block) => block,
        Err(error) => {
            shared.fail(error.to_string());
            return;
        }
    };
    let mut output = match AudioBlock::new(channels, frames) {
        Ok(block) => block,
        Err(error) => {
            shared.fail(error.to_string());
            return;
        }
    };
    let mut bytes = vec![0_u8; samples * 4];
    while let Ok(request) = requests.recv() {
        for channel in 0..channels {
            let source = &request.data[channel * frames..(channel + 1) * frames];
            let target = input.channel_mut(channel);
            target.copy_from_slice(source);
            for (frame, sample) in target.iter().enumerate() {
                let offset = (channel * frames + frame) * 4;
                bytes[offset..offset + 4].copy_from_slice(&sample.to_le_bytes());
            }
        }
        let mut header = [0_u8; 8];
        header[..4].copy_from_slice(b"BLCK");
        header[4..].copy_from_slice(&((samples * 4) as u32).to_le_bytes());
        if let Err(error) = stdin
            .write_all(&header)
            .and_then(|()| stdin.write_all(&bytes))
            .and_then(|()| stdin.flush())
        {
            shared.fail(format!("worker write: {error}"));
            return;
        }
        let mut reply = [0_u8; 8];
        if let Err(error) = stdout.read_exact(&mut reply) {
            shared.fail(format!("worker read header: {error}"));
            return;
        }
        if &reply[..4] != b"AOUT" {
            shared.fail("worker replied with a bad header");
            return;
        }
        let length = u32::from_le_bytes(reply[4..].try_into().expect("four bytes")) as usize;
        if length != samples * 4 {
            shared.fail(format!(
                "worker returned {length} bytes, expected {}",
                samples * 4
            ));
            return;
        }
        if let Err(error) = stdout.read_exact(&mut bytes) {
            shared.fail(format!("worker read audio: {error}"));
            return;
        }
        for channel in 0..channels {
            let data = output.channel_mut(channel);
            for (frame, sample) in data.iter_mut().enumerate() {
                let offset = (channel * frames + frame) * 4;
                *sample = f32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("four"));
            }
        }
        let mut flat = request.data;
        for channel in 0..channels {
            let base = channel * frames;
            flat[base..base + frames].copy_from_slice(output.channel(channel));
        }
        if responses.send(Response { data: flat }).is_err() {
            return;
        }
        shared.completed.fetch_add(1, Ordering::Relaxed);
    }
}

impl Drop for AsyncSandboxedVst3 {
    fn drop(&mut self) {
        self.sender.take();
        self.responses.take();
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl PluginProcessor for AsyncSandboxedVst3 {
    fn process(
        &mut self,
        context: &ProcessContext,
        input: &AudioBlock,
        output: &mut AudioBlock,
    ) -> Result<(), PluginError> {
        self.process_block(context, input, output)
    }

    fn latency(&self) -> u32 {
        self.shared.latency.load(Ordering::Acquire)
    }

    fn tail(&self) -> u32 {
        self.shared.tail.load(Ordering::Acquire)
    }
}

impl Processor for AsyncSandboxedVst3 {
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
        self.shared.latency.load(Ordering::Acquire)
    }

    fn name(&self) -> &str {
        "async-sandboxed-vst3"
    }
}
