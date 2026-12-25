# imgproxy-rs

A Rust port of [imgproxy](https://github.com/imgproxy/imgproxy) on the same libvips.

The Go sources in `/Volumes/DATA/imgproxy` (v4.0.28, commit `5fea4fb`) are the source of truth.
Port the behaviour 1:1: same env variable names, same URL grammar, same error messages and status codes, same order of processing steps.
Do not redesign, do not add features, do not "improve" behaviour. If the Go code looks wrong, port it as it is and report it.

## Rules

- **Everything stays on `/Volumes/DATA`.** Start every shell command that runs `cargo` or `go` with `source /Volumes/DATA/imgproxy-rs/env.sh &&`. It moves `CARGO_HOME`, `TMPDIR` and the Go caches to `.cache/` in this repository. Do not write to the home directory or to `/tmp`. Do not run `rustup`, `brew`, `cargo install` or anything else that installs software.
- **No servers, no benchmarks.** Do not start the imgproxy binary (Go or Rust) and do not run `bench/`. A test may listen on `127.0.0.1:0` inside the test process.
- **No git writes.** Do not commit, stash, reset or check out.
- **Edit only the crates that your task names.** If another crate has a bug or lacks an API you need, work around it in your crate and report it.
- **Add external crates with `cargo add -p <crate> <dep>`**, never by typing a version into `Cargo.toml`. **Never run `cargo remove`**: it deletes entries from the shared `[workspace.dependencies]`. To drop a dependency, delete its line from your crate's `Cargo.toml`. Do not edit the root `Cargo.toml`. Prefer the crates already in `Cargo.lock`.
- **Every `cargo` command can need the network**, because other agents add dependencies to the shared `Cargo.lock` while you work: always put `index.crates.io`, `static.crates.io` and `crates.io` in the command's `allowed_domains`.
- **`unsafe` only in `imgproxy-vips`.**
- The machine is shared and busy. Build and test only your crates: `cargo test -p <crate>`, `cargo clippy -p <crate> --all-targets -- -D warnings`, `cargo fmt -p <crate>`. "Blocking waiting for file lock" means another build holds the target directory: wait for it.
- Search the Go code with `accio` (`accio symbol`, `accio references`, `accio locate`) in `/Volumes/DATA/imgproxy`, read named files directly.

## Layout

One crate per Go package: `crates/<name>`, package `imgproxy-<name>`, where `<name>` is the Go package path with `/` replaced by `-`. A small nested package may be a module of its parent crate. Internal dependencies are declared in `[workspace.dependencies]` of the root `Cargo.toml` and used as `imgproxy-x.workspace = true`.

## Translation conventions

- Go `int` is `i64`, `float64` is `f64`. Convert to C types only at the libvips boundary.
- Errors are `imgproxy_base::errctx::Error`. Read `crates/base/src/errctx.rs` first. It is `Clone` and one pointer wide. Go returns such errors from body readers. To send one through `io::Read`/`AsyncRead`, convert it with `io::Error::from(err)`. Wrapping that `io::Error`, or an error with it in its `source()` chain, gives the original `Error` back. A Go error type that embeds `errctx.TextError` or `errctx.WrappedError` becomes a small struct that implements `std::error::Error`. Add a constructor that wraps it in `errctx::Error` with the same options (`with_status_code`, `with_public_message`, `with_should_report`, `with_prefix`). Match error types with `Error::downcast_ref` where Go uses `errors.As`.
- A Go `Config` with `NewDefaultConfig`, `LoadConfigFromEnv` and `Validate` becomes `Config` with `impl Default`, `Config::load_from_env(env: &imgproxy_env::Env) -> Result<Self>` and `Config::validate(&self) -> Result<()>`. Build it on the descriptors of `imgproxy-env`. The worked example is `crates/env/tests/config_usage.rs`. Copy its shape. `validate` takes a second argument `env: &Env` only when it calls `DESC.warn(env, "...")`, which logs the current value. A constructor that validates its config then takes `&Env` last. Do not thread `&Env` through code that does not warn. `warn` takes no extra fields: a Go warning with fields becomes a direct `tracing::warn!`. No code reads the configuration from the process environment directly. `Env` is a snapshot that `main` takes once. Tests build their own `Env`. Thus no code calls `std::env::set_var`.
- Go `slog` calls become `tracing` macros of the same level.
- Async code runs on `tokio`. HTTP types come from the `http` crate. The server side is `hyper` 1 with `hyper-util` and `http-body-util`. The HTTP client is `reqwest` with `rustls`. Do not add another HTTP stack or a web framework: the port keeps the Go router and middlewares as they are.
- **libvips work never runs on a tokio worker thread.** Go pins the OS thread for the whole of `Processor.ProcessImage` (`runtime.LockOSThread`), because libvips keeps per-thread state (the error buffer, `vips_thread_shutdown`). In Rust the whole synchronous pipeline of one request runs inside one `tokio::task::spawn_blocking` closure, start to finish, with no `.await` inside. Code in `imgproxy-vips`, `imgproxy-processing` and the image parsers is plain synchronous Rust.
- The blocking forms of `imgproxy-asyncbuffer` (`wait`, `read_at`, `reader()`) follow the same rule: call them only from blocking threads. Async code uses `wait_async` and `read_at_async`.
- **A variable that selects a feature that is not ported is a startup error, never ignored.** A crate can omit part of a Go config: a cloud storage, a monitoring backend, an error reporter or a secrets source. Then `load_from_env` returns an error when one of the omitted variables is set. The error gives the name of the variable and says that the feature is not ported.
- Go `context.Context` cancellation becomes a `tokio_util::sync::CancellationToken` or the dropped future, whichever is closer to the Go code.
- Translate the `_test.go` files of the package into Rust tests: they are the acceptance criteria. Keep the test names recognisable. Copy the fixtures a test needs from `/Volumes/DATA/imgproxy/testdata` into `crates/<name>/testdata`.
- **Tests of one binary run as parallel threads of one process.** Go runs the tests of a package one after another. Start libvips in a test only with `imgproxy_vips::init_for_tests()`. Outside the `vips` and `logger` crates, a test never calls `imgproxy_vips::init`, `imgproxy_vips::shutdown` or `imgproxy_logger::init`. Some tests change process-global state (`disable_load_support`, `disable_save_support`, `reset_*_support`, `imgproxy_logger::mute`). Such a test holds a `static Mutex`. Every test of that binary that depends on the same state holds the same `Mutex`.
- Write comments only for what the code does not say: a deviation from Go, an invariant, a libvips quirk.

## Working here as a delegated agent

- Do the work yourself: do not start subagents.
- Do not use browser tools (`mcp__Claude_Browser__*`, `mcp__claude-in-chrome__*`) or any other browser automation.
- Every wait has a limit. Wrap a long command in `timeout <sec>`. Start a build or test run that can take more than about 5 minutes with `run_in_background`. Then wait for its notification. Builds are slow here because the machine is loaded.
- If a step fails twice in the same way, stop and report what you saw instead of trying a third way in silence.
- Write logs and helper scripts only to `/Volumes/DATA/imgproxy-rs/.cache/scratch/<your agent name>/`.
- A crate is done when all of these conditions are true:
  - Every non-test Go file of its package is ported, or listed as not ported with the reason.
  - The Go tests are translated.
  - `cargo test -p <crate>` passes.
  - `cargo clippy -p <crate> --all-targets -- -D warnings` is clean.
  - `cargo fmt -p <crate>` was applied.
- Your final message is the only thing the manager reads. Keep it under 70 lines:
  1. A table `Go file | Rust module | status` (ported, partial, not ported, with the reason).
  2. The last lines of `cargo test` and `cargo clippy` for each crate.
  3. The public API that other crates will call: main types and function signatures.
  4. Deviations from the Go behaviour, and what you are not sure about.
  5. Problems you found in crates that you do not own.
