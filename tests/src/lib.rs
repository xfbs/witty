//! Helpers for headless integration tests of wim.
//!
//! Use `RecordingFrontend` together with `wim_client::run` to drive a fixture
//! component, feed it synthetic events via `RecordingHandle`, and assert on
//! the resulting screen via `RecordedState::screen`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;
use wim_client::{Cell, Frontend, UserEvent};

/// Load a fixture wasm component built by `just build-fixtures`.
pub fn load_fixture(name: &str) -> Vec<u8> {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let path = PathBuf::from(manifest_dir)
        .parent()
        .expect("CARGO_MANIFEST_DIR has no parent")
        .join("target/wim-fixtures")
        .join(format!("{}.wasm", name));
    std::fs::read(&path).unwrap_or_else(|e| {
        panic!(
            "failed to load fixture at {}: {}.\n\
             Did you forget to run `just test` (or `just build-fixtures`)?",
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
    /// Reconstruct the screen by applying every draw in order. Trailing
    /// whitespace on each row is stripped to make assertions readable.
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

/// A test frontend that records every output and emits events from a queue.
pub struct RecordingFrontend {
    inner: Arc<Mutex<RecordedState>>,
    events: mpsc::UnboundedReceiver<Option<UserEvent>>,
}

/// Test-side handle: push events, snapshot recorded state, shut down.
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
    /// Queue an event for the frontend to return from `next_event`.
    pub fn send(&self, ev: UserEvent) {
        let _ = self.sender.send(Some(ev));
    }

    /// Signal the frontend to return `None` from `next_event`, ending the loop.
    pub fn close(&self) {
        let _ = self.sender.send(None);
    }

    /// Take a snapshot of everything recorded so far.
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
