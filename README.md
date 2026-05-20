# witty — WASM-in-TTY

witty is a minimal terminal-native alternative to web browsers. You run `witty
myblog.net/post/123`; the runtime fetches a small WebAssembly component from
the origin, sandboxes it in wasmtime, and lets it render a TUI to your terminal
— with a one-line chrome at the top showing the domain and title. The site
brings its own renderer but is bounded by a small set of host capabilities:
HTTP scoped to its origin, state via a per-origin SQLite database, timers,
websockets.  The contract is one WIT file, so any language with wit-bindgen
support can publish a witty site. It's the web's interaction model (typed URLs,
sandboxed code, capability APIs) at a fraction of the bytes, threat surface,
and chrome.

It isn't intended to replace browsers, but is implemented to be able to work
*alongside* your existing website. It comes with all the functionality you need
to build anything from a terminal view for your blog, to interactive multiplayer
terminal-based games.
