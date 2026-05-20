use std::time::Duration;

use witty_tests::{load_fixture, EngineRun};

#[test]
fn sqlite_round_trip() {
    let engine = EngineRun::new(load_fixture("sqlite"));
    engine.wait_for(Duration::from_secs(5), |s| {
        let screen = s.screen(80, 24);
        screen.contains("ok:") || screen.contains("err:")
    });
    let state = engine.shutdown();
    let screen = state.screen(80, 24);
    assert!(
        screen.contains("ok: body=hello"),
        "expected ok with body=hello, got:\n{}",
        screen,
    );
    assert_eq!(state.title, "sqlite");
}
