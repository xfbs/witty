use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use wim_sdk::ratatui::layout::{Alignment, Constraint, Direction, Layout};
use wim_sdk::ratatui::style::{Color, Modifier, Style};
use wim_sdk::ratatui::text::{Line, Span};
use wim_sdk::ratatui::widgets::Paragraph;
use wim_sdk::{host, wim_main, Frame, Site};

struct Hello {
    path: String,
    ticks: Rc<Cell<u32>>,
}

impl Site for Hello {
    fn new(_w: u16, _h: u16, path: String) -> Self {
        host::set_title("hello");
        let ticks = Rc::new(Cell::new(0u32));
        let ticks2 = ticks.clone();
        wim_sdk::spawn(async move {
            let mut iv = wim_sdk::interval(Duration::from_millis(500));
            loop {
                iv.tick().await;
                ticks2.set(ticks2.get().wrapping_add(1));
            }
        });
        Hello { path, ticks }
    }

    fn render(&mut self, frame: &mut Frame) {
        let area = frame.area();

        let path_str = if self.path.is_empty() { "/" } else { &self.path };

        let lines = vec![
            Line::from(Span::styled(
                "Hello from wim",
                Style::default().add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(format!("path: {}", path_str)),
            Line::from(format!("ticks: {}", self.ticks.get())),
            Line::from(""),
            Line::from(Span::styled(
                "press Ctrl+C to exit",
                Style::default().fg(Color::DarkGray),
            )),
        ];

        let height = lines.len() as u16;
        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(area.height.saturating_sub(height) / 2),
                Constraint::Length(height),
                Constraint::Min(0),
            ])
            .split(area);

        let block = Paragraph::new(lines).alignment(Alignment::Center);
        frame.render_widget(block, layout[1]);
    }
}

wim_main!(Hello);
