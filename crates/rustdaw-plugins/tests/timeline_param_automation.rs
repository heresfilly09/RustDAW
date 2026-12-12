//! A timeline lane writes a real VST3 parameter at block boundaries.

use std::path::PathBuf;

use rustdaw_plugins::param::{AutomationLane, TimelineParamAutomation};
use rustdaw_plugins::Vst3Instance;

#[cfg(windows)]
fn surge_effects() -> PathBuf {
    PathBuf::from(r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3")
}

#[cfg(windows)]
#[test]
fn a_timeline_lane_changes_a_real_surge_parameter() {
    let path = surge_effects();
    assert!(path.is_dir(), "Surge XT Effects is missing");
    let mut plugin = Vst3Instance::load_with(&path, 48_000.0, 512).unwrap();
    let parameter = plugin
        .parameters()
        .iter()
        .find(|parameter| parameter.steps <= 0)
        .or_else(|| plugin.parameters().first())
        .expect("Surge XT has a parameter")
        .id;
    plugin.set_parameter(parameter, 0.5).unwrap();

    let mut lane = AutomationLane::new(parameter);
    lane.add(0, 0.2).unwrap();
    lane.add(960, 0.8).unwrap();
    let mut automation = TimelineParamAutomation::new(lane);

    assert_eq!(
        automation
            .apply_block(&mut plugin, 0, 0)
            .expect("an empty block is a no-op"),
        None
    );
    assert_eq!(
        automation
            .apply_block(&mut plugin, 0, 512)
            .expect("write the first point"),
        Some(0.2)
    );
    let read_first = plugin.parameter(parameter).expect("read back");
    println!("parameter {parameter}: first {read_first}");
    assert!((read_first - 0.2).abs() < 1e-6);
    assert_eq!(automation.applied(), 1);

    let midpoint = automation
        .apply_block(&mut plugin, 512, 512)
        .expect("ramp to the midpoint")
        .expect("a lane value");
    assert!((midpoint - 0.52).abs() < 1e-5);
    assert_eq!(automation.applied(), 2);
    let repeated = automation
        .apply_block(&mut plugin, 512, 512)
        .expect("reuse the same block value")
        .expect("a lane value");
    assert!((repeated - 0.52).abs() < 1e-5);
    assert_eq!(automation.applied(), 2);

    assert_eq!(
        automation
            .apply_block(&mut plugin, 960, 512)
            .expect("write the second point"),
        Some(0.8)
    );
    let read_second = plugin.parameter(parameter).expect("read back");
    println!("parameter {parameter}: second {read_second}");
    assert!((read_second - 0.8).abs() < 1e-6);
    assert_eq!(automation.applied(), 3);

    let mut lane = AutomationLane::new(u32::MAX);
    lane.add(0, 0.5).unwrap();
    let mut missing = TimelineParamAutomation::new(lane);
    assert!(missing.apply_block(&mut plugin, 0, 512).is_err());
}
