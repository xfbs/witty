//! witty SDK — site authors build against this.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::collections::HashSet;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use ratatui::backend::{Backend, WindowSize};
use ratatui::buffer::Cell as RCell;
use ratatui::layout::{Position, Rect, Size};
use ratatui::style::Color;
use ratatui::Terminal;

wit_bindgen::generate!({
    path: "../witty.wit",
    world: "witty-site",
    pub_export_macro: true,
    default_bindings_module: "witty_sdk",
});

pub use witty::abi::host;
pub use witty::abi::host::{Header, Request, SqlError, SqlRow, Value};
pub use exports::witty::abi::guest::{Event, FetchResult, KeyEvent, MouseEvent, SqlExecEvent, SqlOpenEvent, SqlQueryEvent};

// Convenient construction of `Value` from Rust primitives so users can write
// `&[42.into(), "hi".into()]`.
impl From<i64> for Value { fn from(v: i64) -> Self { Value::Integer(v) } }
impl From<i32> for Value { fn from(v: i32) -> Self { Value::Integer(v as i64) } }
impl From<u32> for Value { fn from(v: u32) -> Self { Value::Integer(v as i64) } }
impl From<f64> for Value { fn from(v: f64) -> Self { Value::Real(v) } }
impl From<&str> for Value { fn from(v: &str) -> Self { Value::Text(v.to_string()) } }
impl From<String> for Value { fn from(v: String) -> Self { Value::Text(v) } }
impl From<Vec<u8>> for Value { fn from(v: Vec<u8>) -> Self { Value::Blob(v) } }
impl From<&[u8]> for Value { fn from(v: &[u8]) -> Self { Value::Blob(v.to_vec()) } }

pub use ratatui;
pub type Frame<'a> = ratatui::Frame<'a>;

pub trait Site: 'static + Sized {
    fn new(width: u16, height: u16, path: String) -> Self;
    fn on_event(&mut self, _event: Event) {}
    fn render(&mut self, frame: &mut Frame);
}

// ---------- ratatui Backend over witty host imports ----------

pub struct WittyBackend {
    width: u16,
    height: u16,
    cursor: Position,
    cursor_visible: bool,
}

impl WittyBackend {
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

impl Backend for WittyBackend {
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
                    x, y, ch: ' ' as u32, fg: 0, bg: 0, mods: 0,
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

// ---------- Async executor ----------

type TaskFut = Pin<Box<dyn Future<Output = ()> + 'static>>;

struct Executor {
    tasks: Vec<TaskFut>,
}

impl Executor {
    const fn new() -> Self {
        Executor { tasks: Vec::new() }
    }

    fn push(&mut self, fut: TaskFut) {
        self.tasks.push(fut);
    }

    fn run_until_settled(&mut self) {
        // We don't wire up real wakers — every event that could unblock a future
        // updates the relevant pending slot before we poll. Re-polling every task
        // until no one makes progress is enough.
        let waker: &Waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        loop {
            let mut made_progress = false;
            let mut i = 0;
            while i < self.tasks.len() {
                match self.tasks[i].as_mut().poll(&mut cx) {
                    Poll::Ready(()) => {
                        let _ = self.tasks.swap_remove(i);
                        made_progress = true;
                    }
                    Poll::Pending => i += 1,
                }
            }
            if !made_progress {
                break;
            }
        }
    }
}

thread_local! {
    static EXECUTOR: RefCell<Executor> = const { RefCell::new(Executor::new()) };
    static NEXT_FETCH_ID: Cell<u32> = const { Cell::new(1) };
    static NEXT_TIMER_ID: Cell<u32> = const { Cell::new(1) };
    static NEXT_SQL_REQ_ID: Cell<u32> = const { Cell::new(1) };
    static PENDING_FETCHES: RefCell<HashMap<u32, Option<FetchResult>>> = RefCell::new(HashMap::new());
    static PENDING_TIMERS: RefCell<HashSet<u32>> = RefCell::new(HashSet::new());
    static PENDING_SQL_OPEN: RefCell<HashMap<u32, Option<Result<u32, SqlError>>>> = RefCell::new(HashMap::new());
    static PENDING_SQL_QUERY: RefCell<HashMap<u32, Option<Result<Vec<SqlRow>, SqlError>>>> = RefCell::new(HashMap::new());
    static PENDING_SQL_EXEC: RefCell<HashMap<u32, Option<Result<u64, SqlError>>>> = RefCell::new(HashMap::new());
}

/// Spawn a future onto the SDK's single-threaded executor.
///
/// The future must own its captured state — typically you'll `clone()` an
/// `Rc<RefCell<...>>` and `move` it in.
pub fn spawn<F: Future<Output = ()> + 'static>(fut: F) {
    EXECUTOR.with(|e| e.borrow_mut().push(Box::pin(fut)));
}

// ---- sleep / interval ----

struct TimerFut {
    id: u32,
}

impl Future for TimerFut {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        let fired = PENDING_TIMERS.with(|t| t.borrow_mut().remove(&self.id));
        if fired { Poll::Ready(()) } else { Poll::Pending }
    }
}

fn alloc_timer_id() -> u32 {
    NEXT_TIMER_ID.with(|c| {
        let v = c.get();
        c.set(v.wrapping_add(1).max(1));
        v
    })
}

/// Wait for the given duration. Returns when the host fires our timer.
pub fn sleep(duration: Duration) -> impl Future<Output = ()> {
    let id = alloc_timer_id();
    let ms = duration.as_millis().min(u32::MAX as u128) as u32;
    host::timer_once(id, ms);
    TimerFut { id }
}

/// A repeating timer driven by the host. Each `tick().await` resolves after
/// `period`. The host fires at fixed wall-clock intervals (no drift). Dropping
/// the `Interval` stops the host firing.
pub struct Interval {
    id: u32,
}

impl Interval {
    pub fn new(period: Duration) -> Self {
        let id = alloc_timer_id();
        let ms = period.as_millis().min(u32::MAX as u128) as u32;
        host::timer_interval(id, ms);
        Interval { id }
    }

    pub fn tick(&mut self) -> impl Future<Output = ()> {
        TimerFut { id: self.id }
    }
}

impl Drop for Interval {
    fn drop(&mut self) {
        host::timer_clear(self.id);
    }
}

pub fn interval(period: Duration) -> Interval {
    Interval::new(period)
}

// ---- fetch ----

struct FetchFut {
    req_id: u32,
}

impl Future for FetchFut {
    type Output = FetchResult;
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<FetchResult> {
        PENDING_FETCHES.with(|p| {
            let mut map = p.borrow_mut();
            if let Some(slot) = map.get_mut(&self.req_id) {
                if let Some(res) = slot.take() {
                    map.remove(&self.req_id);
                    return Poll::Ready(res);
                }
            }
            Poll::Pending
        })
    }
}

fn alloc_fetch_id() -> u32 {
    NEXT_FETCH_ID.with(|c| {
        let v = c.get();
        c.set(v.wrapping_add(1).max(1));
        v
    })
}

/// Issue an HTTP request. Returns when the host posts back a result.
pub fn fetch(req: Request) -> impl Future<Output = FetchResult> {
    let req_id = alloc_fetch_id();
    PENDING_FETCHES.with(|p| { p.borrow_mut().insert(req_id, None); });
    host::fetch(req_id, &req);
    FetchFut { req_id }
}

/// Convenience: GET request.
pub fn get(url: impl Into<String>) -> impl Future<Output = FetchResult> {
    fetch(Request {
        url: url.into(),
        method: "GET".into(),
        headers: Vec::new(),
        body: None,
    })
}

// ---- SQL ----

pub mod sql {
    use super::*;

    fn alloc_req_id() -> u32 {
        NEXT_SQL_REQ_ID.with(|c| {
            let v = c.get();
            c.set(v.wrapping_add(1).max(1));
            v
        })
    }

    struct OpenFut { req_id: u32 }
    impl Future for OpenFut {
        type Output = Result<u32, SqlError>;
        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
            PENDING_SQL_OPEN.with(|p| {
                let mut m = p.borrow_mut();
                if let Some(slot) = m.get_mut(&self.req_id) {
                    if let Some(r) = slot.take() {
                        m.remove(&self.req_id);
                        return Poll::Ready(r);
                    }
                }
                Poll::Pending
            })
        }
    }

    struct QueryFut { req_id: u32 }
    impl Future for QueryFut {
        type Output = Result<Vec<SqlRow>, SqlError>;
        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
            PENDING_SQL_QUERY.with(|p| {
                let mut m = p.borrow_mut();
                if let Some(slot) = m.get_mut(&self.req_id) {
                    if let Some(r) = slot.take() {
                        m.remove(&self.req_id);
                        return Poll::Ready(r);
                    }
                }
                Poll::Pending
            })
        }
    }

    struct ExecFut { req_id: u32 }
    impl Future for ExecFut {
        type Output = Result<u64, SqlError>;
        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
            PENDING_SQL_EXEC.with(|p| {
                let mut m = p.borrow_mut();
                if let Some(slot) = m.get_mut(&self.req_id) {
                    if let Some(r) = slot.take() {
                        m.remove(&self.req_id);
                        return Poll::Ready(r);
                    }
                }
                Poll::Pending
            })
        }
    }

    /// A SQLite connection. Drops close the host-side connection.
    pub struct Connection {
        conn_id: u32,
    }

    impl Connection {
        /// Open a fresh connection to the origin's database.
        pub async fn open() -> Result<Self, SqlError> {
            let req_id = alloc_req_id();
            PENDING_SQL_OPEN.with(|p| { p.borrow_mut().insert(req_id, None); });
            host::sql_open(req_id);
            let conn_id = OpenFut { req_id }.await?;
            Ok(Connection { conn_id })
        }

        pub async fn query(&self, sql: &str, params: &[Value]) -> Result<Vec<SqlRow>, SqlError> {
            let req_id = alloc_req_id();
            PENDING_SQL_QUERY.with(|p| { p.borrow_mut().insert(req_id, None); });
            host::sql_query(req_id, self.conn_id, sql, params);
            QueryFut { req_id }.await
        }

        pub async fn exec(&self, sql: &str, params: &[Value]) -> Result<u64, SqlError> {
            let req_id = alloc_req_id();
            PENDING_SQL_EXEC.with(|p| { p.borrow_mut().insert(req_id, None); });
            host::sql_exec(req_id, self.conn_id, sql, params);
            ExecFut { req_id }.await
        }

        pub async fn begin(&self) -> Result<(), SqlError> {
            self.exec("BEGIN", &[]).await.map(|_| ())
        }
        pub async fn commit(&self) -> Result<(), SqlError> {
            self.exec("COMMIT", &[]).await.map(|_| ())
        }
        pub async fn rollback(&self) -> Result<(), SqlError> {
            self.exec("ROLLBACK", &[]).await.map(|_| ())
        }
    }

    impl Drop for Connection {
        fn drop(&mut self) {
            host::sql_close(self.conn_id);
        }
    }
}

// ---- Event delivery from the runtime ----

fn deliver_event_to_async(e: &Event) {
    match e {
        Event::Fetch(r) => {
            PENDING_FETCHES.with(|p| {
                let mut map = p.borrow_mut();
                if let Some(slot) = map.get_mut(&r.req_id) {
                    *slot = Some(r.clone());
                }
            });
        }
        Event::Timer(id) => {
            PENDING_TIMERS.with(|t| { t.borrow_mut().insert(*id); });
        }
        Event::SqlOpen(ev) => {
            PENDING_SQL_OPEN.with(|p| {
                let mut m = p.borrow_mut();
                if let Some(slot) = m.get_mut(&ev.req_id) {
                    *slot = Some(ev.outcome.clone());
                }
            });
        }
        Event::SqlQuery(ev) => {
            PENDING_SQL_QUERY.with(|p| {
                let mut m = p.borrow_mut();
                if let Some(slot) = m.get_mut(&ev.req_id) {
                    *slot = Some(ev.outcome.clone());
                }
            });
        }
        Event::SqlExec(ev) => {
            PENDING_SQL_EXEC.with(|p| {
                let mut m = p.borrow_mut();
                if let Some(slot) = m.get_mut(&ev.req_id) {
                    *slot = Some(ev.outcome.clone());
                }
            });
        }
        _ => {}
    }
}

fn drive_executor() {
    EXECUTOR.with(|e| e.borrow_mut().run_until_settled());
}

// ---------- Runtime ----------

trait AppDyn {
    fn handle(&mut self, e: Event);
    fn render_now(&mut self);
}

struct App<S: Site> {
    site: S,
    terminal: Terminal<WittyBackend>,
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

        deliver_event_to_async(&e);
        drive_executor();

        self.site.on_event(e);
        drive_executor();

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
    let backend = WittyBackend::new(width, height);
    let terminal = Terminal::new(backend).expect("WittyBackend never errors on init");
    let site = S::new(width, height, path);
    // S::new may have spawned tasks — drive them to first await before we paint.
    drive_executor();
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
macro_rules! witty_main {
    ($s:ty) => {
        struct __WittyEntry;
        impl $crate::exports::witty::abi::guest::Guest for __WittyEntry {
            fn init(width: u16, height: u16, path: ::std::string::String) {
                $crate::boot::<$s>(width, height, path);
            }
            fn on_event(e: $crate::Event) {
                $crate::dispatch(e);
            }
        }
        $crate::export!(__WittyEntry);
    };
}
