//! wim SDK — site authors build against this.
//!
//! Typical use:
//! ```ignore
//! use wim_sdk::{wim_main, Site, Frame};
//!
//! struct MySite;
//! impl Site for MySite {
//!     fn new(_w: u16, _h: u16, _path: String) -> Self { MySite }
//!     fn render(&mut self, frame: &mut Frame) { /* draw widgets */ }
//! }
//! wim_main!(MySite);
//! ```

use std::cell::RefCell;
use std::io;

use ratatui::backend::{Backend, WindowSize};
use ratatui::buffer::Cell as RCell;
use ratatui::layout::{Position, Rect, Size};
use ratatui::style::Color;
use ratatui::Terminal;

wit_bindgen::generate!({
    path: "../wim.wit",
    world: "wim-site",
    pub_export_macro: true,
    default_bindings_module: "wim_sdk",
});

// Re-export the generated host imports so user code can call them directly
// (e.g. wim_sdk::host::set_title("...")).
pub use wim::abi::host;
pub use exports::wim::abi::guest::{Event, FetchResult, KeyEvent, MouseEvent};

// Re-export ratatui for site authors to construct widgets without an extra dep.
pub use ratatui;
pub type Frame<'a> = ratatui::Frame<'a>;

/// What every wim site implements.
pub trait Site: 'static + Sized {
    fn new(width: u16, height: u16, path: String) -> Self;
    fn on_event(&mut self, _event: Event) {}
    fn render(&mut self, frame: &mut Frame);
}

// ---------- ratatui Backend over the wim host imports ----------

pub struct WimBackend {
    width: u16,
    height: u16,
    cursor: Position,
    cursor_visible: bool,
}

impl WimBackend {
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            width,
            height,
            cursor: Position::new(0, 0),
            cursor_visible: false,
        }
    }
}

fn encode_color(c: Color) -> u32 {
    match c {
        Color::Reset => 0,
        Color::Rgb(r, g, b) => {
            let v = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
            if v == 0 { 1 } else { v }
        }
        Color::Black => 0x010101,
        Color::White => 0xFFFFFF,
        Color::Red => 0xCC0000,
        Color::Green => 0x00CC00,
        Color::Yellow => 0xCCCC00,
        Color::Blue => 0x0000CC,
        Color::Magenta => 0xCC00CC,
        Color::Cyan => 0x00CCCC,
        Color::Gray => 0xCCCCCC,
        Color::DarkGray => 0x808080,
        Color::LightRed => 0xFF6666,
        Color::LightGreen => 0x66FF66,
        Color::LightYellow => 0xFFFF66,
        Color::LightBlue => 0x6666FF,
        Color::LightMagenta => 0xFF66FF,
        Color::LightCyan => 0x66FFFF,
        Color::Indexed(_) => 0xCCCCCC,
    }
}

impl Backend for WimBackend {
    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a RCell)>,
    {
        let cells: Vec<host::Cell> = content
            .map(|(x, y, c)| host::Cell {
                x,
                y,
                ch: c.symbol().chars().next().unwrap_or(' ') as u32,
                fg: encode_color(c.fg),
                bg: encode_color(c.bg),
                mods: c.modifier.bits() as u16,
            })
            .collect();
        host::draw(&cells);
        Ok(())
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.cursor_visible = false;
        host::set_cursor(self.cursor.x, self.cursor.y, false);
        Ok(())
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.cursor_visible = true;
        host::set_cursor(self.cursor.x, self.cursor.y, true);
        Ok(())
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        Ok(self.cursor)
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, p: P) -> io::Result<()> {
        self.cursor = p.into();
        host::set_cursor(self.cursor.x, self.cursor.y, self.cursor_visible);
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        let mut cells = Vec::with_capacity(self.width as usize * self.height as usize);
        for y in 0..self.height {
            for x in 0..self.width {
                cells.push(host::Cell {
                    x,
                    y,
                    ch: ' ' as u32,
                    fg: 0,
                    bg: 0,
                    mods: 0,
                });
            }
        }
        host::draw(&cells);
        Ok(())
    }

    fn size(&self) -> io::Result<Size> {
        Ok(Size { width: self.width, height: self.height })
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: Size { width: self.width, height: self.height },
            pixels: Size { width: 0, height: 0 },
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// ---------- Runtime ----------

trait AppDyn {
    fn handle(&mut self, e: Event);
    fn render_now(&mut self);
}

struct App<S: Site> {
    site: S,
    terminal: Terminal<WimBackend>,
}

impl<S: Site> AppDyn for App<S> {
    fn handle(&mut self, e: Event) {
        if let Event::Resize((w, h)) = e {
            {
                let b = self.terminal.backend_mut();
                b.width = w;
                b.height = h;
            }
            let _ = self.terminal.resize(Rect::new(0, 0, w, h));
        }
        self.site.on_event(e);
        self.render_now();
    }
    fn render_now(&mut self) {
        let _ = self.terminal.draw(|f| self.site.render(f));
    }
}

thread_local! {
    static APP: RefCell<Option<Box<dyn AppDyn>>> = const { RefCell::new(None) };
}

#[doc(hidden)]
pub fn boot<S: Site>(width: u16, height: u16, path: String) {
    let backend = WimBackend::new(width, height);
    let terminal = Terminal::new(backend).expect("WimBackend never errors on init");
    let site = S::new(width, height, path);
    let mut app: Box<dyn AppDyn> = Box::new(App { site, terminal });
    app.render_now();
    APP.with(|s| *s.borrow_mut() = Some(app));
}

#[doc(hidden)]
pub fn dispatch(e: Event) {
    APP.with(|s| {
        if let Some(app) = s.borrow_mut().as_mut() {
            app.handle(e);
        }
    });
}

/// Wire up a `Site` impl as the wasm module's entry point.
#[macro_export]
macro_rules! wim_main {
    ($s:ty) => {
        struct __WimEntry;
        impl $crate::exports::wim::abi::guest::Guest for __WimEntry {
            fn init(width: u16, height: u16, path: ::std::string::String) {
                $crate::boot::<$s>(width, height, path);
            }
            fn on_event(e: $crate::Event) {
                $crate::dispatch(e);
            }
        }
        $crate::export!(__WimEntry);
    };
}
