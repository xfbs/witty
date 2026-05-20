use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use wasmtime::{
    component::{Component, Linker, ResourceTable},
    Config, Engine, Store,
};

wasmtime::component::bindgen!({
    path: "../witty.wit",
    world: "witty-site",
});

pub use exports::witty::abi::guest::{FetchResult, KeyEvent, MouseEvent};
pub use witty::abi::host::{Cell, Header, Request, SqlError, SqlRow, Value};

use exports::witty::abi::guest as guest_exports;
use witty::abi::host as host_iface;

#[derive(Debug, Clone)]
pub enum UserEvent {
    Key { code: u32, mods: u32 },
    Resize { width: u16, height: u16 },
    Quit,
}

pub trait Frontend {
    fn set_path(&mut self, _path: &str) {}
    fn set_title(&mut self, _title: &str) {}
    fn log(&mut self, _level: u32, _msg: &str) {}
    fn draw(&mut self, _cells: &[Cell]) {}
    fn set_cursor(&mut self, _x: u16, _y: u16, _visible: bool) {}
    fn next_event(&mut self) -> impl std::future::Future<Output = Option<UserEvent>> + '_;
}

enum BgEvent {
    Fetch { req_id: u32, status: u32, body: Vec<u8> },
    Timer { id: u32 },
    SqlOpen { req_id: u32, result: Result<u32, SqlError> },
    SqlQuery { req_id: u32, result: Result<Vec<SqlRow>, SqlError> },
    SqlExec { req_id: u32, result: Result<u64, SqlError> },
}

enum SqlWork {
    Query { req_id: u32, sql: String, params: Vec<Value> },
    Exec { req_id: u32, sql: String, params: Vec<Value> },
}

struct HostState<F> {
    view_w: u16,
    view_h: u16,
    frontend: F,
    bg_tx: mpsc::UnboundedSender<BgEvent>,
    http: reqwest::Client,
    timers: HashMap<u32, AbortHandle>,
    sql_db_path: Option<PathBuf>,
    sql_connections: HashMap<u32, std_mpsc::Sender<SqlWork>>,
    sql_next_conn_id: u32,
    #[allow(dead_code)]
    table: ResourceTable,
}

impl<F: Frontend> host_iface::Host for HostState<F> {
    fn set_path(&mut self, path: String) { self.frontend.set_path(&path); }
    fn set_title(&mut self, title: String) { self.frontend.set_title(&title); }
    fn log(&mut self, level: u32, msg: String) { self.frontend.log(level, &msg); }

    fn draw(&mut self, cells: Vec<Cell>) {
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
                if tx.send(BgEvent::Timer { id }).is_err() { break; }
            }
        });
        self.timers.insert(id, h.abort_handle());
    }

    fn timer_clear(&mut self, id: u32) {
        if let Some(h) = self.timers.remove(&id) { h.abort(); }
    }

    fn fetch(&mut self, req_id: u32, req: Request) {
        let tx = self.bg_tx.clone();
        let client = self.http.clone();
        tokio::task::spawn_local(async move {
            let method = req.method.parse::<reqwest::Method>().unwrap_or(reqwest::Method::GET);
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

    fn sql_open(&mut self, req_id: u32) {
        let Some(db_path) = self.sql_db_path.clone() else {
            let _ = self.bg_tx.send(BgEvent::SqlOpen {
                req_id,
                result: Err(SqlError::NoDatabase),
            });
            return;
        };
        let conn_id = self.sql_next_conn_id;
        self.sql_next_conn_id += 1;

        let (work_tx, work_rx) = std_mpsc::channel::<SqlWork>();
        let bg_tx = self.bg_tx.clone();
        std::thread::spawn(move || sql_worker(db_path, conn_id, req_id, work_rx, bg_tx));
        self.sql_connections.insert(conn_id, work_tx);
    }

    fn sql_close(&mut self, conn_id: u32) {
        // Dropping the sender ends the worker's recv loop.
        self.sql_connections.remove(&conn_id);
    }

    fn sql_query(&mut self, req_id: u32, conn_id: u32, sql: String, params: Vec<Value>) {
        let Some(tx) = self.sql_connections.get(&conn_id) else {
            let _ = self.bg_tx.send(BgEvent::SqlQuery {
                req_id,
                result: Err(SqlError::Other(format!("unknown conn-id {conn_id}"))),
            });
            return;
        };
        if tx.send(SqlWork::Query { req_id, sql, params }).is_err() {
            let _ = self.bg_tx.send(BgEvent::SqlQuery {
                req_id,
                result: Err(SqlError::Other("connection closed".into())),
            });
        }
    }

    fn sql_exec(&mut self, req_id: u32, conn_id: u32, sql: String, params: Vec<Value>) {
        let Some(tx) = self.sql_connections.get(&conn_id) else {
            let _ = self.bg_tx.send(BgEvent::SqlExec {
                req_id,
                result: Err(SqlError::Other(format!("unknown conn-id {conn_id}"))),
            });
            return;
        };
        if tx.send(SqlWork::Exec { req_id, sql, params }).is_err() {
            let _ = self.bg_tx.send(BgEvent::SqlExec {
                req_id,
                result: Err(SqlError::Other("connection closed".into())),
            });
        }
    }
}

fn sql_worker(
    db_path: PathBuf,
    conn_id: u32,
    open_req_id: u32,
    work_rx: std_mpsc::Receiver<SqlWork>,
    bg_tx: mpsc::UnboundedSender<BgEvent>,
) {
    let conn = match rusqlite::Connection::open(&db_path) {
        Ok(c) => c,
        Err(e) => {
            let _ = bg_tx.send(BgEvent::SqlOpen {
                req_id: open_req_id,
                result: Err(SqlError::Other(e.to_string())),
            });
            return;
        }
    };
    let _ = conn.busy_timeout(Duration::from_millis(500));
    let _ = bg_tx.send(BgEvent::SqlOpen {
        req_id: open_req_id,
        result: Ok(conn_id),
    });

    while let Ok(work) = work_rx.recv() {
        match work {
            SqlWork::Query { req_id, sql, params } => {
                let result = run_query(&conn, &sql, &params);
                let _ = bg_tx.send(BgEvent::SqlQuery { req_id, result });
            }
            SqlWork::Exec { req_id, sql, params } => {
                let result = run_exec(&conn, &sql, &params);
                let _ = bg_tx.send(BgEvent::SqlExec { req_id, result });
            }
        }
    }
}

fn run_query(conn: &rusqlite::Connection, sql: &str, params: &[Value]) -> Result<Vec<SqlRow>, SqlError> {
    let mut stmt = conn.prepare(sql).map_err(sql_err)?;
    let n_cols = stmt.column_count();
    let rsql_params: Vec<rusqlite::types::Value> = params.iter().map(value_to_rusqlite).collect();
    let mut rows = stmt
        .query(rusqlite::params_from_iter(rsql_params.iter()))
        .map_err(sql_err)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(sql_err)? {
        let mut values = Vec::with_capacity(n_cols);
        for i in 0..n_cols {
            let v: rusqlite::types::Value = row.get(i).map_err(sql_err)?;
            values.push(rusqlite_to_value(v));
        }
        out.push(SqlRow { values });
    }
    Ok(out)
}

fn run_exec(conn: &rusqlite::Connection, sql: &str, params: &[Value]) -> Result<u64, SqlError> {
    let rsql_params: Vec<rusqlite::types::Value> = params.iter().map(value_to_rusqlite).collect();
    conn.execute(sql, rusqlite::params_from_iter(rsql_params.iter()))
        .map(|n| n as u64)
        .map_err(sql_err)
}

fn value_to_rusqlite(v: &Value) -> rusqlite::types::Value {
    match v {
        Value::Null => rusqlite::types::Value::Null,
        Value::Integer(i) => rusqlite::types::Value::Integer(*i),
        Value::Real(f) => rusqlite::types::Value::Real(*f),
        Value::Text(s) => rusqlite::types::Value::Text(s.clone()),
        Value::Blob(b) => rusqlite::types::Value::Blob(b.clone()),
    }
}

fn rusqlite_to_value(v: rusqlite::types::Value) -> Value {
    match v {
        rusqlite::types::Value::Null => Value::Null,
        rusqlite::types::Value::Integer(i) => Value::Integer(i),
        rusqlite::types::Value::Real(f) => Value::Real(f),
        rusqlite::types::Value::Text(s) => Value::Text(s),
        rusqlite::types::Value::Blob(b) => Value::Blob(b),
    }
}

fn sql_err(e: rusqlite::Error) -> SqlError {
    use rusqlite::ErrorCode;
    if let rusqlite::Error::SqliteFailure(err, msg) = &e {
        let detail = msg.clone().unwrap_or_else(|| e.to_string());
        return match err.code {
            ErrorCode::DatabaseBusy => SqlError::Busy,
            ErrorCode::ConstraintViolation => SqlError::Constraint(detail),
            _ => SqlError::Other(detail),
        };
    }
    let msg = e.to_string();
    if msg.contains("syntax") {
        SqlError::Syntax(msg)
    } else {
        SqlError::Other(msg)
    }
}

pub fn run<F: Frontend + 'static>(
    component_bytes: &[u8],
    path: String,
    view_size: (u16, u16),
    db_path: Option<PathBuf>,
    frontend: F,
) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let local = tokio::task::LocalSet::new();
    local.block_on(
        &rt,
        run_async(component_bytes.to_vec(), path, view_size, db_path, frontend),
    )
}

async fn run_async<F: Frontend + 'static>(
    component_bytes: Vec<u8>,
    path: String,
    (view_w, view_h): (u16, u16),
    db_path: Option<PathBuf>,
    frontend: F,
) -> Result<()> {
    let mut config = Config::new();
    config.wasm_component_model(true);
    let engine = Engine::new(&config)?;
    let component = Component::from_binary(&engine, &component_bytes)
        .context("failed to load component")?;

    let (bg_tx, mut bg_rx) = mpsc::unbounded_channel::<BgEvent>();
    let http = reqwest::Client::builder()
        .user_agent(concat!("witty/", env!("CARGO_PKG_VERSION")))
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
        sql_db_path: db_path,
        sql_connections: HashMap::new(),
        sql_next_conn_id: 1,
        table: ResourceTable::new(),
    };
    let mut store = Store::new(&engine, state);
    let bindings = WittySite::instantiate(&mut store, &component, &linker)?;
    let guest = bindings.witty_abi_guest();

    guest.call_init(&mut store, view_w, view_h, &path)?;

    loop {
        tokio::select! {
            biased;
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
                    BgEvent::SqlOpen { req_id, result } => {
                        let ev = guest_exports::SqlOpenEvent { req_id, outcome: result };
                        guest.call_on_event(&mut store, &guest_exports::Event::SqlOpen(ev))?;
                    }
                    BgEvent::SqlQuery { req_id, result } => {
                        let ev = guest_exports::SqlQueryEvent { req_id, outcome: result };
                        guest.call_on_event(&mut store, &guest_exports::Event::SqlQuery(ev))?;
                    }
                    BgEvent::SqlExec { req_id, result } => {
                        let ev = guest_exports::SqlExecEvent { req_id, outcome: result };
                        guest.call_on_event(&mut store, &guest_exports::Event::SqlExec(ev))?;
                    }
                }
            }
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
        }
    }

    Ok(())
}
