//! Minimal test fixture: renders the literal text "ready" at (0, 0).
//! Tests assert that this text appears on screen after `init`.

use wim_sdk::ratatui::widgets::Paragraph;
use wim_sdk::{host, wim_main, Frame, Site};

struct Minimal;

impl Site for Minimal {
    fn new(_w: u16, _h: u16, _path: String) -> Self {
        host::set_title("minimal");
        Minimal
    }

    fn render(&mut self, frame: &mut Frame) {
        frame.render_widget(Paragraph::new("ready"), frame.area());
    }
}

wim_main!(Minimal);
