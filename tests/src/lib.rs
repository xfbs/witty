//! Helpers for headless integration tests of witty.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use witty_client::{Cell, Frontend, UserEvent};

pub fn load_fixture(name: &str) -> Vec<u8> {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let path = PathBuf::from(manifest_dir)
        .parent()
        .expect("CARGO_MANIFEST_DIR has no parent")
        .join("target/witty-fixtures")
        .join(format!("{}.wasm", name));
    std::fs::read(&path).unwrap_or_else(|e| {
        panic!(
            "failed to load fixture at {}: {}.\n\
             Did you forget to run `just test` (or `just fixtures`)?",
            path.display(),
            e,
        )
    })
}

#[derive(Default, Clone)]
pub struct RecordedState {
    pub path: String,
    pub title: String,
    pub draws: Vec<Vec<Cell>>,
    pub cursor: Option<(u16, u16, bool)>,
}

impl RecordedState {
    pub fn screen(&self, w: u16, h: u16) -> String {
        let mut grid = vec![vec![' '; w as usize]; h as usize];
        for draw in &self.draws {
            for cell in draw {
                let x = cell.x as usize;
                let y = cell.y as usize;
                if x < w as usize && y < h as usize {
                    grid[y][x] = char::from_u32(cell.ch).unwrap_or('?');
                }
            }
        }
        grid.into_iter()
            .map(|row| row.into_iter().collect::<String>().trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub struct RecordingFrontend {
    inner: Arc<Mutex<RecordedState>>,
    events: mpsc::UnboundedReceiver<Option<UserEvent>>,
}

#[derive(Clone)]
pub struct RecordingHandle {
    inner: Arc<Mutex<RecordedState>>,
    sender: mpsc::UnboundedSender<Option<UserEvent>>,
}

impl RecordingFrontend {
    pub fn new() -> (Self, RecordingHandle) {
        let inner = Arc::new(Mutex::new(RecordedState::default()));
        let (tx, rx) = mpsc::unbounded_channel();
        (
            RecordingFrontend { inner: inner.clone(), events: rx },
            RecordingHandle { inner, sender: tx },
        )
    }
}

impl RecordingHandle {
    pub fn send(&self, ev: UserEvent) {
        let _ = self.sender.send(Some(ev));
    }
    pub fn close(&self) {
        let _ = self.sender.send(None);
    }
    pub fn snapshot(&self) -> RecordedState {
        self.inner.lock().expect("RecordedState poisoned").clone()
    }
}

impl Frontend for RecordingFrontend {
    fn set_path(&mut self, path: &str) {
        self.inner.lock().unwrap().path = path.to_string();
    }
    fn set_title(&mut self, title: &str) {
        self.inner.lock().unwrap().title = title.to_string();
    }
    fn draw(&mut self, cells: &[Cell]) {
        self.inner.lock().unwrap().draws.push(cells.to_vec());
    }
    fn set_cursor(&mut self, x: u16, y: u16, visible: bool) {
        self.inner.lock().unwrap().cursor = Some((x, y, visible));
    }
    async fn next_event(&mut self) -> Option<UserEvent> {
        self.events.recv().await.flatten()
    }
}

/// Runs an engine on a background thread so the test can poll its recorded
/// state, inject events, and finally shut it down. Each `EngineRun` gets its
/// own fresh SQLite tempdir.
pub struct EngineRun {
    thread: Option<JoinHandle<anyhow::Result<()>>>,
    handle: RecordingHandle,
    _tmpdir: tempfile::TempDir,
}

impl EngineRun {
    pub fn new(bytes: Vec<u8>) -> Self {
        let (frontend, handle) = RecordingFrontend::new();
        let h2 = handle.clone();
        let tmpdir = tempfile::tempdir().expect("create tempdir");
        let db_path = tmpdir.path().join("witty.sqlite");
        let thread = std::thread::spawn(move || {
            witty_client::run(&bytes, "/".into(), (80, 24), Some(db_path), frontend)
        });
        EngineRun {
            thread: Some(thread),
            handle: h2,
            _tmpdir: tmpdir,
        }
    }

    pub fn send(&self, ev: UserEvent) {
        self.handle.send(ev);
    }

    pub fn snapshot(&self) -> RecordedState {
        self.handle.snapshot()
    }

    /// Block until `predicate` returns true on the recorded state, or `timeout`
    /// expires. Polls every 20 ms. Panics on timeout, dumping the screen.
    pub fn wait_for<F>(&self, timeout: Duration, mut predicate: F)
    where
        F: FnMut(&RecordedState) -> bool,
    {
        let start = Instant::now();
        loop {
            {
                let s = self.handle.snapshot();
                if predicate(&s) {
                    return;
                }
            }
            if start.elapsed() > timeout {
                let s = self.handle.snapshot();
                panic!(
                    "timed out after {:?}; screen at timeout:\n{}",
                    timeout,
                    s.screen(80, 24),
                );
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Signal shutdown and join the engine thread. Returns the final snapshot.
    pub fn shutdown(mut self) -> RecordedState {
        self.handle.close();
        if let Some(t) = self.thread.take() {
            t.join().expect("engine thread panicked").expect("engine returned error");
        }
        self.handle.snapshot()
    }
}

impl Drop for EngineRun {
    fn drop(&mut self) {
        // If the test panicked before calling shutdown, still try to release
        // the engine thread so the test runner doesn't hang.
        self.handle.close();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
