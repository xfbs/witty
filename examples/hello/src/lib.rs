use wim_sdk::ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use wim_sdk::ratatui::style::{Color, Modifier, Style};
use wim_sdk::ratatui::text::{Line, Span};
use wim_sdk::ratatui::widgets::Paragraph;
use wim_sdk::{host, wim_main, Frame, Site};

struct Hello {
    path: String,
}

impl Site for Hello {
    fn new(_w: u16, _h: u16, path: String) -> Self {
        host::set_title("hello");
        Hello { path }
    }

    fn render(&mut self, frame: &mut Frame) {
        let area = frame.area();

        let lines = vec![
            Line::from(Span::styled(
                "Hello from wim",
                Style::default().add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(format!(
                "path: {}",
                if self.path.is_empty() { "/" } else { &self.path }
            )),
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

        // For neatness: paint the whole area background-clear by rendering a blank
        // top + bottom band. ratatui already clears unchanged cells, so we don't
        // need to do anything here in practice.
        let _: Rect = layout[0];
    }
}

wim_main!(Hello);
