use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use wasmtime::{
    component::{Component, Linker, ResourceTable},
    Config, Engine, Store,
};

wasmtime::component::bindgen!({
    path: "../wim.wit",
    world: "wim-site",
});

pub use exports::wim::abi::guest::{FetchResult, KeyEvent, MouseEvent};
pub use wim::abi::host::{Cell, Header, Request};

use exports::wim::abi::guest as guest_exports;
use wim::abi::host as host_iface;

/// User-facing event the frontend produces.
#[derive(Debug, Clone)]
pub enum UserEvent {
    Key { code: u32, mods: u32 },
    Resize { width: u16, height: u16 },
    Quit,
}

/// Everything wim needs from "the thing showing pixels and reading keys."
///
/// The engine handles network, timers, async — the frontend only deals with
/// the terminal-shaped surface. Implement this for crossterm (the cli does),
/// for a test harness, for a web canvas, etc.
pub trait Frontend {
    fn set_path(&mut self, _path: &str) {}
    fn set_title(&mut self, _title: &str) {}
    fn log(&mut self, _level: u32, _msg: &str) {}
    fn draw(&mut self, _cells: &[Cell]) {}
    fn set_cursor(&mut self, _x: u16, _y: u16, _visible: bool) {}

    /// Wait for the next user-driven event. Return `None` if the frontend
    /// is shutting down (e.g., stdin closed).
    fn next_event(&mut self) -> impl std::future::Future<Output = Option<UserEvent>> + '_;
}

enum BgEvent {
    Fetch { req_id: u32, status: u32, body: Vec<u8> },
    Timer { id: u32 },
}

struct HostState<F> {
    view_w: u16,
    view_h: u16,
    frontend: F,
    bg_tx: mpsc::UnboundedSender<BgEvent>,
    http: reqwest::Client,
    timers: HashMap<u32, AbortHandle>,
    #[allow(dead_code)]
    table: ResourceTable,
}

impl<F: Frontend> host_iface::Host for HostState<F> {
    fn set_path(&mut self, path: String) {
        self.frontend.set_path(&path);
    }

    fn set_title(&mut self, title: String) {
        self.frontend.set_title(&title);
    }

    fn log(&mut self, level: u32, msg: String) {
        self.frontend.log(level, &msg);
    }

    fn draw(&mut self, cells: Vec<Cell>) {
        // Drop cells outside the viewport so the frontend can trust coords.
        let view_w = self.view_w;
        let view_h = self.view_h;
        let filtered: Vec<Cell> = cells
            .into_iter()
            .filter(|c| c.x < view_w && c.y < view_h)
            .collect();
        self.frontend.draw(&filtered);
    }

    fn set_cursor(&mut self, x: u16, y: u16, visible: bool) {
        self.frontend.set_cursor(x, y, visible);
    }

    fn exec(&mut self, _url: String) {}
    fn navigate(&mut self, _url: String) {}

    fn kv_get(&mut self, _key: String) -> Option<Vec<u8>> { None }
    fn kv_set(&mut self, _key: String, _value: Vec<u8>) {}
    fn kv_delete(&mut self, _key: String) {}

    fn now_ms(&mut self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    fn timer_once(&mut self, id: u32, delay_ms: u32) {
        let tx = self.bg_tx.clone();
        let h = tokio::task::spawn_local(async move {
            tokio::time::sleep(Duration::from_millis(delay_ms as u64)).await;
            let _ = tx.send(BgEvent::Timer { id });
        });
        self.timers.insert(id, h.abort_handle());
    }

    fn timer_interval(&mut self, id: u32, period_ms: u32) {
        let tx = self.bg_tx.clone();
        let h = tokio::task::spawn_local(async move {
            let mut iv = tokio::time::interval(Duration::from_millis(period_ms as u64));
            iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            iv.tick().await;
            loop {
                iv.tick().await;
                if tx.send(BgEvent::Timer { id }).is_err() {
                    break;
                }
            }
        });
        self.timers.insert(id, h.abort_handle());
    }

    fn timer_clear(&mut self, id: u32) {
        if let Some(h) = self.timers.remove(&id) {
            h.abort();
        }
    }

    fn fetch(&mut self, req_id: u32, req: Request) {
        let tx = self.bg_tx.clone();
        let client = self.http.clone();
        tokio::task::spawn_local(async move {
            let method = req
                .method
                .parse::<reqwest::Method>()
                .unwrap_or(reqwest::Method::GET);
            let mut builder = client.request(method, &req.url);
            for h in &req.headers {
                builder = builder.header(&h.name, &h.value);
            }
            if let Some(body) = req.body {
                builder = builder.body(body);
            }
            let (status, body) = match builder.send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16() as u32;
                    let body = resp.bytes().await.map(|b| b.to_vec()).unwrap_or_default();
                    (status, body)
                }
                Err(_) => (0, Vec::new()),
            };
            let _ = tx.send(BgEvent::Fetch { req_id, status, body });
        });
    }

    fn ws_open(&mut self, _ws_id: u32, _url: String) {}
    fn ws_send(&mut self, _ws_id: u32, _data: Vec<u8>) {}
    fn ws_close(&mut self, _ws_id: u32) {}
}

pub fn run<F: Frontend + 'static>(
    component_bytes: &[u8],
    path: String,
    view_size: (u16, u16),
    frontend: F,
) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let local = tokio::task::LocalSet::new();
    local.block_on(
        &rt,
        run_async(component_bytes.to_vec(), path, view_size, frontend),
    )
}

async fn run_async<F: Frontend + 'static>(
    component_bytes: Vec<u8>,
    path: String,
    (view_w, view_h): (u16, u16),
    frontend: F,
) -> Result<()> {
    let mut config = Config::new();
    config.wasm_component_model(true);
    let engine = Engine::new(&config)?;
    let component = Component::from_binary(&engine, &component_bytes)
        .context("failed to load component")?;

    let (bg_tx, mut bg_rx) = mpsc::unbounded_channel::<BgEvent>();
    let http = reqwest::Client::builder()
        .user_agent(concat!("wim/", env!("CARGO_PKG_VERSION")))
        .build()?;

    let mut linker: Linker<HostState<F>> = Linker::new(&engine);
    host_iface::add_to_linker(&mut linker, |s: &mut HostState<F>| s)?;

    let state = HostState {
        view_w,
        view_h,
        frontend,
        bg_tx,
        http,
        timers: HashMap::new(),
        table: ResourceTable::new(),
    };
    let mut store = Store::new(&engine, state);
    let bindings = WimSite::instantiate(&mut store, &component, &linker)?;
    let guest = bindings.wim_abi_guest();

    guest.call_init(&mut store, view_w, view_h, &path)?;

    loop {
        tokio::select! {
            ev = store.data_mut().frontend.next_event() => {
                let ev = match ev {
                    Some(e) => e,
                    None => break,
                };
                match ev {
                    UserEvent::Key { code, mods } => {
                        let ke = KeyEvent { code, mods };
                        guest.call_on_event(&mut store, &guest_exports::Event::Key(ke))?;
                    }
                    UserEvent::Resize { width, height } => {
                        {
                            let s = store.data_mut();
                            s.view_w = width;
                            s.view_h = height;
                        }
                        guest.call_on_event(
                            &mut store,
                            &guest_exports::Event::Resize((width, height)),
                        )?;
                    }
                    UserEvent::Quit => break,
                }
            }
            msg = bg_rx.recv() => {
                let Some(msg) = msg else { break; };
                match msg {
                    BgEvent::Fetch { req_id, status, body } => {
                        let r = FetchResult { req_id, status, body };
                        guest.call_on_event(&mut store, &guest_exports::Event::Fetch(r))?;
                    }
                    BgEvent::Timer { id } => {
                        guest.call_on_event(&mut store, &guest_exports::Event::Timer(id))?;
                    }
                }
            }
        }
    }

    Ok(())
}
