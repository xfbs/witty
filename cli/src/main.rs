use std::io::{stdout, Write};
use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use crossterm::{
    cursor,
    event::{self, Event as CtEvent, EventStream, KeyCode, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Color, Print, ResetColor, SetBackgroundColor, SetForegroundColor},
    terminal::{self, ClearType},
};
use futures_util::StreamExt;
use witty_client::{Cell, Frontend, UserEvent};

fn main() -> Result<()> {
    let arg = std::env::args()
        .nth(1)
        .context("usage: witty <path-to-component.wasm | domain>")?;

    let path = std::path::Path::new(&arg);
    if !path.exists() {
        bail!("for v1, pass a path to a local .wasm component file. got: {arg}");
    }

    let bytes = std::fs::read(path).with_context(|| format!("reading {arg}"))?;
    let domain = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string();

    let (term_w, term_h) = terminal::size()?;
    let _guard = TerminalGuard::enter()?;

    {
        let mut out = stdout();
        queue!(out, terminal::Clear(ClearType::All))?;
        paint_chrome(&mut out, &domain, "", term_w)?;
        out.flush()?;
    }

    let view_size = (term_w, term_h.saturating_sub(1));
    let data_dir = data_dir();
    std::fs::create_dir_all(&data_dir).ok();
    let db_path = data_dir.join(format!("{}.sqlite", domain));

    let frontend = CrosstermFrontend {
        domain,
        title: String::new(),
        term_w,
        view_w: view_size.0,
        view_h: view_size.1,
        stream: EventStream::new(),
        dirty_chrome: false,
    };

    witty_client::run(&bytes, "/".to_string(), view_size, Some(db_path), frontend)
}

fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_DATA_HOME") {
        return PathBuf::from(dir).join("witty");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local/share/witty");
    }
    std::env::temp_dir().join("witty")
}

struct CrosstermFrontend {
    domain: String,
    title: String,
    term_w: u16,
    view_w: u16,
    view_h: u16,
    stream: EventStream,
    dirty_chrome: bool,
}

impl Frontend for CrosstermFrontend {
    fn set_title(&mut self, title: &str) {
        self.title = title.to_string();
        self.dirty_chrome = true;
    }

    fn draw(&mut self, cells: &[Cell]) {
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
            let _ = paint_chrome(&mut out, &self.domain, &self.title, self.term_w);
            self.dirty_chrome = false;
        }
        let _ = out.flush();
    }

    fn set_cursor(&mut self, x: u16, y: u16, visible: bool) {
        let mut out = stdout();
        if visible {
            let _ = execute!(out, cursor::MoveTo(x, y + 1), cursor::Show);
        } else {
            let _ = execute!(out, cursor::Hide);
        }
    }

    async fn next_event(&mut self) -> Option<UserEvent> {
        loop {
            let next = self.stream.next().await?;
            let ev = match next {
                Ok(e) => e,
                Err(_) => return None,
            };
            match ev {
                CtEvent::Key(k) if k.kind == KeyEventKind::Press => {
                    if k.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(k.code, KeyCode::Char('c'))
                    {
                        return Some(UserEvent::Quit);
                    }
                    let (code, mods) = translate_key(k);
                    return Some(UserEvent::Key { code, mods });
                }
                CtEvent::Resize(w, h) => {
                    self.term_w = w;
                    self.view_w = w;
                    self.view_h = h.saturating_sub(1);
                    // Repaint chrome immediately so it fills the new width.
                    let mut out = stdout();
                    let _ = paint_chrome(&mut out, &self.domain, &self.title, self.term_w);
                    let _ = out.flush();
                    return Some(UserEvent::Resize { width: self.view_w, height: self.view_h });
                }
                _ => continue,
            }
        }
    }
}

fn paint_chrome<W: Write>(out: &mut W, domain: &str, title: &str, term_w: u16) -> Result<()> {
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
    if c == 0 {
        return Color::Reset;
    }
    let r = ((c >> 16) & 0xFF) as u8;
    let g = ((c >> 8) & 0xFF) as u8;
    let b = (c & 0xFF) as u8;
    Color::Rgb { r, g, b }
}

fn translate_key(k: event::KeyEvent) -> (u32, u32) {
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
    (code, mods)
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
