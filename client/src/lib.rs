use anyhow::{Context, Result};
use crossterm::{
    cursor,
    event::{self, Event as CtEvent, KeyCode, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Color, Print, ResetColor, SetBackgroundColor, SetForegroundColor},
    terminal::{self, ClearType},
};
use std::io::{stdout, Write};
use wasmtime::{
    component::{Component, Linker, ResourceTable},
    Config, Engine, Store,
};

wasmtime::component::bindgen!({
    path: "../wim.wit",
    world: "wim-site",
});

use wim::abi::host as host_iface;
use host_iface::Cell as HostCell;
use exports::wim::abi::guest as guest_exports;

pub struct HostState {
    pub path: String,
    pub title: String,
    pub domain: String,
    pub view_w: u16,  // viewport width
    pub view_h: u16,  // viewport height (terminal height - 1 for chrome)
    pub term_w: u16,
    pub term_h: u16,
    pub cursor: Option<(u16, u16)>,
    pub table: ResourceTable,
    dirty_chrome: bool,
}

impl HostState {
    fn new(domain: String, path: String, term_w: u16, term_h: u16) -> Self {
        Self {
            domain,
            path,
            title: String::new(),
            view_w: term_w,
            view_h: term_h.saturating_sub(1),
            term_w,
            term_h,
            cursor: None,
            table: ResourceTable::new(),
            dirty_chrome: true,
        }
    }
}

impl host_iface::Host for HostState {
    fn set_path(&mut self, path: String) {
        self.path = path;
        self.dirty_chrome = true;
    }

    fn set_title(&mut self, title: String) {
        self.title = title;
        self.dirty_chrome = true;
    }

    fn log(&mut self, _level: u32, _msg: String) {
        // TODO: route to a log file; stderr would corrupt the TUI
    }

    fn draw(&mut self, cells: Vec<HostCell>) {
        let mut out = stdout();
        for c in cells {
            if c.x >= self.view_w || c.y >= self.view_h {
                continue;
            }
            let _ = queue!(
                out,
                cursor::MoveTo(c.x, c.y + 1),
                SetForegroundColor(decode_color(c.fg)),
                SetBackgroundColor(decode_color(c.bg)),
                Print(char::from_u32(c.ch).unwrap_or('?')),
                ResetColor,
            );
        }
        if self.dirty_chrome {
            let _ = draw_chrome(&mut out, &self.domain, &self.title, self.term_w);
            self.dirty_chrome = false;
        }
        let _ = out.flush();
    }

    fn set_cursor(&mut self, x: u16, y: u16, visible: bool) {
        let mut out = stdout();
        if visible {
            self.cursor = Some((x, y));
            let _ = execute!(out, cursor::MoveTo(x, y + 1), cursor::Show);
        } else {
            self.cursor = None;
            let _ = execute!(out, cursor::Hide);
        }
    }

    fn exec(&mut self, _url: String) {
        // TODO: signal the run loop to swap blob
    }

    fn navigate(&mut self, _url: String) {
        // TODO: signal the run loop to navigate
    }

    fn kv_get(&mut self, _key: String) -> Option<Vec<u8>> { None }
    fn kv_set(&mut self, _key: String, _value: Vec<u8>) {}
    fn kv_delete(&mut self, _key: String) {}

    fn now_ms(&mut self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
    fn timer_set(&mut self, _id: u32, _delay_ms: u32) {}
    fn timer_clear(&mut self, _id: u32) {}

    fn fetch(&mut self, _req_id: u32, _req: host_iface::Request) {}
    fn ws_open(&mut self, _ws_id: u32, _url: String) {}
    fn ws_send(&mut self, _ws_id: u32, _data: Vec<u8>) {}
    fn ws_close(&mut self, _ws_id: u32) {}
}

fn draw_chrome<W: Write>(out: &mut W, domain: &str, title: &str, term_w: u16) -> Result<()> {
    let text = if title.is_empty() {
        domain.to_string()
    } else {
        format!("{} — {}", domain, title)
    };
    let mut padded = format!(" {} ", text);
    if padded.len() > term_w as usize {
        padded.truncate(term_w as usize);
    } else {
        padded.extend(std::iter::repeat(' ').take(term_w as usize - padded.len()));
    }
    queue!(
        out,
        cursor::MoveTo(0, 0),
        SetForegroundColor(Color::Black),
        SetBackgroundColor(Color::White),
        Print(padded),
        ResetColor,
    )?;
    Ok(())
}

fn decode_color(c: u32) -> Color {
    // 0 == reset (we treat as Reset)
    if c == 0 {
        return Color::Reset;
    }
    // Otherwise: 0xRRGGBB, with top bit set to distinguish from "reset"
    let r = ((c >> 16) & 0xFF) as u8;
    let g = ((c >> 8) & 0xFF) as u8;
    let b = (c & 0xFF) as u8;
    Color::Rgb { r, g, b }
}

fn translate_key(k: event::KeyEvent) -> guest_exports::KeyEvent {
    let code = match k.code {
        KeyCode::Char(c) => c as u32,
        KeyCode::Enter => 0x0D,
        KeyCode::Esc => 0x1B,
        KeyCode::Backspace => 0x08,
        KeyCode::Tab => 0x09,
        KeyCode::Left => 0x80,
        KeyCode::Right => 0x81,
        KeyCode::Up => 0x82,
        KeyCode::Down => 0x83,
        KeyCode::Home => 0x84,
        KeyCode::End => 0x85,
        KeyCode::PageUp => 0x86,
        KeyCode::PageDown => 0x87,
        KeyCode::Delete => 0x7F,
        _ => 0,
    };
    let mut mods = 0u32;
    if k.modifiers.contains(KeyModifiers::SHIFT) { mods |= 1; }
    if k.modifiers.contains(KeyModifiers::CONTROL) { mods |= 2; }
    if k.modifiers.contains(KeyModifiers::ALT) { mods |= 4; }
    guest_exports::KeyEvent { code, mods }
}

pub fn run(component_bytes: &[u8], domain: String, path: String) -> Result<()> {
    let mut config = Config::new();
    config.wasm_component_model(true);
    let engine = Engine::new(&config)?;
    let component = Component::from_binary(&engine, component_bytes)
        .context("failed to load component (is it a wasm component, not just a core module?)")?;

    let mut linker: Linker<HostState> = Linker::new(&engine);
    host_iface::add_to_linker(&mut linker, |s: &mut HostState| s)?;

    let (term_w, term_h) = terminal::size()?;
    let state = HostState::new(domain.clone(), path.clone(), term_w, term_h);
    let mut store = Store::new(&engine, state);

    let bindings = WimSite::instantiate(&mut store, &component, &linker)?;
    let guest = bindings.wim_abi_guest();

    let _guard = TerminalGuard::enter()?;

    // initial chrome paint
    {
        let mut out = stdout();
        queue!(out, terminal::Clear(ClearType::All))?;
        draw_chrome(&mut out, &domain, "", term_w)?;
        out.flush()?;
    }

    let (vw0, vh0) = { let s = store.data(); (s.view_w, s.view_h) };
    guest.call_init(&mut store, vw0, vh0, &path)?;

    loop {
        let ev = event::read()?;
        match ev {
            CtEvent::Key(k) if k.kind == KeyEventKind::Press => {
                // Reserved chord: Ctrl+C exits wim (not forwarded to guest)
                if k.modifiers.contains(KeyModifiers::CONTROL)
                    && matches!(k.code, KeyCode::Char('c'))
                {
                    break;
                }
                let ke = translate_key(k);
                guest.call_on_event(&mut store, &guest_exports::Event::Key(ke))?;
            }
            CtEvent::Resize(w, h) => {
                {
                    let s = store.data_mut();
                    s.term_w = w;
                    s.term_h = h;
                    s.view_w = w;
                    s.view_h = h.saturating_sub(1);
                    s.dirty_chrome = true;
                }
                let (vw, vh) = { let s = store.data(); (s.view_w, s.view_h) };
                guest.call_on_event(&mut store, &guest_exports::Event::Resize((vw, vh)))?;
            }
            _ => {}
        }
    }

    Ok(())
}

struct TerminalGuard;
impl TerminalGuard {
    fn enter() -> Result<Self> {
        terminal::enable_raw_mode()?;
        execute!(stdout(), terminal::EnterAlternateScreen, cursor::Hide)?;
        Ok(Self)
    }
}
impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = execute!(stdout(), cursor::Show, terminal::LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
    }
}
