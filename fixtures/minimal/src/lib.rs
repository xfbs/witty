//! Minimal test fixture: renders the literal text "ready" at (0, 0).
//! Tests assert that this text appears on screen after `init`.

use witty_sdk::ratatui::widgets::Paragraph;
use witty_sdk::{host, witty_main, Frame, Site};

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

witty_main!(Minimal);
