list:
  @just --list

hello:
  cargo build --release
  mkdir -p target/examples
  cargo build -p witty-hello --target wasm32-unknown-unknown --release
  wasm-tools component new target/wasm32-unknown-unknown/release/witty_hello.wasm -o target/examples/hello.wasm
  target/release/witty target/examples/hello.wasm

fixtures:
  mkdir -p target/witty-fixtures
  cargo build -p witty-fixture-minimal -p witty-fixture-sqlite --target wasm32-unknown-unknown --release
  wasm-tools component new target/wasm32-unknown-unknown/release/witty_fixture_minimal.wasm -o target/witty-fixtures/minimal.wasm
  wasm-tools component new target/wasm32-unknown-unknown/release/witty_fixture_sqlite.wasm -o target/witty-fixtures/sqlite.wasm

test: fixtures
  cargo test -p witty-tests
