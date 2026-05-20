list:
  @just --list

hello:
  cargo build --release
  mkdir -p target/examples
  cargo build -p wim-hello --target wasm32-unknown-unknown --release
  wasm-tools component new target/wasm32-unknown-unknown/release/wim_hello.wasm -o target/examples/hello.wasm
  target/release/wim target/examples/hello.wasm

fixtures:
  mkdir -p target/wim-fixtures
  cargo build -p wim-fixture-minimal -p wim-fixture-sqlite --target wasm32-unknown-unknown --release
  wasm-tools component new target/wasm32-unknown-unknown/release/wim_fixture_minimal.wasm -o target/wim-fixtures/minimal.wasm
  wasm-tools component new target/wasm32-unknown-unknown/release/wim_fixture_sqlite.wasm -o target/wim-fixtures/sqlite.wasm

test: fixtures
  cargo test -p wim-tests
