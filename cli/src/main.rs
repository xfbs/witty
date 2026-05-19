use anyhow::{bail, Context, Result};

fn main() -> Result<()> {
    let arg = std::env::args().nth(1).context("usage: wim <path-to-component.wasm | domain>")?;

    // v1: only local files. Network fetching comes next.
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

    wim_client::run(&bytes, domain, "/".to_string())
}
