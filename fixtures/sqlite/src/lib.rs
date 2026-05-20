//! SQLite test fixture: opens a connection, creates a table, inserts a row,
//! reads it back, renders the result so tests can assert on it.

use std::cell::RefCell;
use std::rc::Rc;

use witty_sdk::ratatui::widgets::Paragraph;
use witty_sdk::sql::Connection;
use witty_sdk::{host, witty_main, Frame, Site, Value};

struct SqliteSite {
    status: Rc<RefCell<String>>,
}

impl Site for SqliteSite {
    fn new(_w: u16, _h: u16, _path: String) -> Self {
        host::set_title("sqlite");
        let status = Rc::new(RefCell::new("starting".to_string()));
        let s2 = status.clone();
        witty_sdk::spawn(async move {
            let out = match round_trip().await {
                Ok(body) => format!("ok: body={}", body),
                Err(msg) => format!("err: {}", msg),
            };
            *s2.borrow_mut() = out;
        });
        SqliteSite { status }
    }

    fn render(&mut self, frame: &mut Frame) {
        let s = self.status.borrow().clone();
        frame.render_widget(Paragraph::new(s), frame.area());
    }
}

async fn round_trip() -> Result<String, String> {
    let conn = Connection::open().await.map_err(|e| format!("open: {:?}", e))?;

    conn.exec(
        "CREATE TABLE IF NOT EXISTS items (id INTEGER PRIMARY KEY, body TEXT)",
        &[],
    )
    .await
    .map_err(|e| format!("create: {:?}", e))?;

    conn.exec("DELETE FROM items", &[])
        .await
        .map_err(|e| format!("delete: {:?}", e))?;

    conn.exec(
        "INSERT INTO items (body) VALUES (?)",
        &[Value::Text("hello".into())],
    )
    .await
    .map_err(|e| format!("insert: {:?}", e))?;

    let rows = conn
        .query("SELECT body FROM items", &[])
        .await
        .map_err(|e| format!("select: {:?}", e))?;

    let body = rows
        .first()
        .and_then(|r| r.values.first())
        .and_then(|v| match v {
            Value::Text(s) => Some(s.clone()),
            _ => None,
        })
        .ok_or_else(|| "expected one Text row".to_string())?;

    Ok(body)
}

witty_main!(SqliteSite);
