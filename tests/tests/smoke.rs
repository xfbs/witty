use std::time::Duration;

use witty_tests::{load_fixture, EngineRun};

#[test]
fn minimal_renders_ready() {
    let engine = EngineRun::new(load_fixture("minimal"));
    engine.wait_for(Duration::from_secs(2), |s| s.screen(80, 24).contains("ready"));
    let state = engine.shutdown();
    assert!(state.screen(80, 24).contains("ready"));
    assert_eq!(state.title, "minimal");
}
