//! Child process that loads a VST3 module away from the audio host.
//!
//! `probe <path>` reports the exported entry point. `host <path> <rate>
//! <frames> <channels>` loads and activates an effect, prints `READY
//! <latency> <tail>` and then answers planar block requests on stdin.

use std::io::{Read, Write};

use rustdaw_engine::AudioBlock;
use rustdaw_plugins::process::ProcessContext;
use rustdaw_plugins::scan::probe_module;
use rustdaw_plugins::vst3::Vst3Instance;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let result = match args.get(1).map(String::as_str) {
        Some("probe") => probe(args.get(2)),
        Some("host") => host(&args),
        _ => Err(
            "usage: rustdaw-plugin-worker probe <path> | host <path> <rate> <frames> <channels>"
                .to_string(),
        ),
    };
    if let Err(error) = result {
        println!("ERROR {error}");
        let _ = std::io::stdout().flush();
        std::process::exit(1);
    }
}

fn probe(path: Option<&String>) -> Result<(), String> {
    let path = path.ok_or_else(|| "probe needs a path".to_string())?;
    let exports = probe_module(std::path::Path::new(path)).map_err(|error| error.to_string())?;
    let entry = match exports.entry() {
        Some(rustdaw_plugins::scan::EntryPoint::Vst3Factory) => "vst3",
        Some(rustdaw_plugins::scan::EntryPoint::Vst2Main) => "vst2",
        Some(rustdaw_plugins::scan::EntryPoint::ClapEntry) => "clap",
        None => "none",
    };
    println!("{entry}");
    Ok(())
}

fn host(args: &[String]) -> Result<(), String> {
    let path = args.get(2).ok_or_else(|| "host needs a path".to_string())?;
    let rate: u32 = parse_arg(args.get(3), "sample rate")?;
    let frames: usize = parse_arg(args.get(4), "frames")?;
    let channels: usize = parse_arg(args.get(5), "channels")?;
    let mut plugin = Vst3Instance::load_with(std::path::Path::new(path), f64::from(rate), frames)
        .map_err(|error| error.to_string())?;
    let mut input = AudioBlock::new(channels, frames).map_err(|error| error.to_string())?;
    let mut output = AudioBlock::new(channels, frames).map_err(|error| error.to_string())?;
    println!(
        "READY {} {}",
        plugin.latency_samples(),
        plugin.tail_samples()
    );
    std::io::stdout()
        .flush()
        .map_err(|error| error.to_string())?;
    let expected = frames
        .checked_mul(channels)
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| "block is too large".to_string())?;
    let mut bytes = vec![0_u8; expected];
    let mut response = Vec::with_capacity(expected + 8);
    let hang_ms = std::env::var("RUSTDAW_PLUGIN_WORKER_HANG_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok());
    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    let mut start_sample = 0_u64;
    loop {
        let mut header = [0_u8; 8];
        match stdin.read_exact(&mut header) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error.to_string()),
        }
        if &header[..4] != b"BLCK" {
            return Err("bad block header".into());
        }
        let length = u32::from_le_bytes(header[4..8].try_into().expect("four bytes")) as usize;
        if length != expected {
            return Err(format!("block is {length} bytes, expected {expected}"));
        }
        stdin
            .read_exact(&mut bytes)
            .map_err(|error| error.to_string())?;
        if let Some(ms) = hang_ms {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
        for channel in 0..channels {
            let target = input.channel_mut(channel);
            for (frame, sample) in target.iter_mut().enumerate() {
                let offset = (channel * frames + frame) * 4;
                *sample =
                    f32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("four bytes"));
            }
        }
        let context = ProcessContext::new(rate, frames, start_sample);
        plugin
            .process_block(&context, &input, &mut output)
            .map_err(|error| error.to_string())?;
        start_sample = start_sample.saturating_add(frames as u64);
        response.clear();
        response.extend_from_slice(b"AOUT");
        response.extend_from_slice(&(length as u32).to_le_bytes());
        for channel in 0..channels {
            for sample in output.channel(channel) {
                response.extend_from_slice(&sample.to_le_bytes());
            }
        }
        stdout
            .write_all(&response)
            .map_err(|error| error.to_string())?;
        stdout.flush().map_err(|error| error.to_string())?;
    }
}

fn parse_arg<T: std::str::FromStr>(value: Option<&String>, name: &str) -> Result<T, String>
where
    T::Err: std::fmt::Display,
{
    value
        .ok_or_else(|| format!("host needs {name}"))?
        .parse()
        .map_err(|error| format!("bad {name}: {error}"))
}
