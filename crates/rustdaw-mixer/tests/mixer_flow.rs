//! One end-to-end fixed-block flow: strip -> post-fader send -> return ->
//! master -> meter.

use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::AudioBlock;
use rustdaw_mixer::{AuxBus, ChannelStrip, MasterBus, Meter, Send, SendBank};

const RATE: u32 = 48_000;
const FRAMES: usize = 64;

#[test]
fn a_strip_send_return_and_master_render_one_block() {
    let context = BlockContext::new(RATE, FRAMES, 0);
    let input = AudioBlock::filled(2, FRAMES, 1.0).unwrap();

    let mut strip = ChannelStrip::new("track 1", 2, FRAMES).unwrap();
    strip.set_gain(0.5).unwrap();
    let mut post = AudioBlock::new(2, FRAMES).unwrap();
    strip
        .process(&context, Inputs::direct(&[&input]), &mut post)
        .unwrap();
    assert_eq!(post.channel(0), &[0.5; FRAMES]);

    let mut sends = SendBank::new();
    sends.add(Send::new(0, 0.25, false).unwrap()).unwrap();
    let mut buses = [AuxBus::new("reverb", 2, FRAMES).unwrap()];
    sends.route(&input, &post, &mut buses).unwrap();

    let mut mix = AudioBlock::new(2, FRAMES).unwrap();
    mix.copy_from(&post).unwrap();
    buses[0].render(&mut mix).unwrap();
    assert_eq!(mix.channel(0), &[0.625; FRAMES]);

    let mut master = MasterBus::new(RATE, 2, FRAMES).unwrap();
    master.set_limiter_enabled(false);
    let mut output = AudioBlock::new(2, FRAMES).unwrap();
    master.render(&context, &[&mix], &mut output).unwrap();
    assert_eq!(output.channel(0), &[0.625; FRAMES]);

    let mut meter = Meter::new(RATE, 2).unwrap();
    let reading = meter.measure(&output).unwrap();
    assert!((reading.peak[0] - 0.625).abs() < 1e-6);
    assert!((reading.rms[0] - 0.625).abs() < 1e-6);
}
