use wim_tests::{load_fixture, RecordingFrontend};

#[test]
fn minimal_renders_ready() {
    let bytes = load_fixture("minimal");
    let (frontend, handle) = RecordingFrontend::new();

    // After init paints, signal end-of-stream so the run loop returns.
    handle.close();

    wim_client::run(&bytes, "/".to_string(), (80, 24), frontend).unwrap();

    let state = handle.snapshot();
    let screen = state.screen(80, 24);
    assert!(
        screen.contains("ready"),
        "expected 'ready' on the screen, got:\n{}",
        screen,
    );
    assert_eq!(state.title, "minimal");
}
