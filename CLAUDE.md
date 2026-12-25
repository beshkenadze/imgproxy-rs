# imgproxy-rs

This repository is a Rust port of [imgproxy](https://github.com/imgproxy/imgproxy).
It uses the same libvips as imgproxy.

The Go sources in `/Volumes/DATA/imgproxy` (v4.0.28, commit `5fea4fb`) are the specification of the port.
Port the behavior 1:1. Keep these items the same as in the Go code:

- the names of the environment variables
- the URL grammar
- the error messages and the status codes
- the order of the processing steps

Do not redesign the code. Do not add features. Do not "improve" the behavior.
If the Go code looks wrong, port it as it is. Then report the problem.

## Rules

- **Keep everything on `/Volumes/DATA`.** Start each shell command that runs `cargo` or `go` with `source /Volumes/DATA/imgproxy-rs/env.sh &&`. This script moves `CARGO_HOME`, `TMPDIR` and the Go caches to `.cache/` in this repository. Do not write to the home directory or to `/tmp`. Do not run `rustup`, `brew`, `cargo install` or other commands that install software.
- **Do not start servers. Do not run benchmarks.** Do not start the imgproxy binary (Go or Rust). Do not run anything in `bench/`. A test can listen on `127.0.0.1:0` inside the test process.
- **Do not write to git.** Do not make a commit, a stash, a reset or a checkout.
- **Edit only the crates that your task names.** If another crate has a bug or lacks an API that you need, use a workaround in your crate. Then report the problem.
- **Add external crates with `cargo add -p <crate> <dep>`.** Never add an external crate by typing a version into `Cargo.toml`. Do not edit the root `Cargo.toml`. Prefer the crates that are already in `Cargo.lock`.
- **Never run `cargo remove`.** It deletes entries from the shared `[workspace.dependencies]`. To remove a dependency, delete its line from the `Cargo.toml` of your crate.
- **Each `cargo` command can need the network.** Other agents add dependencies to the shared `Cargo.lock` while you work. Always put `index.crates.io`, `static.crates.io` and `crates.io` in the `allowed_domains` of the command.
- **Use `unsafe` only in `imgproxy-vips`.**
- The machine is shared and busy. Build and test only your crates. Use these commands:
  - `cargo test -p <crate>`
  - `cargo clippy -p <crate> --all-targets -- -D warnings`
  - `cargo fmt -p <crate>`
- The message "Blocking waiting for file lock" means that another build holds the target directory. Wait until that build releases the directory.
- Search the Go code in `/Volumes/DATA/imgproxy` with `accio` (`accio symbol`, `accio references`, `accio locate`). Read named files directly.

## Layout

Each Go package has one crate.
The crate is in `crates/<name>`, and its package name is `imgproxy-<name>`.
`<name>` is the path of the Go package with `-` in the place of each `/`.
A small nested package can be a module of its parent crate.
The root `Cargo.toml` declares the internal dependencies in `[workspace.dependencies]`.
A crate uses them as `imgproxy-x.workspace = true`.

## Translation conventions

- Go `int` becomes `i64`. Go `float64` becomes `f64`. Convert to C types only at the libvips boundary.
- The error type is `imgproxy_base::errctx::Error`. Read `crates/base/src/errctx.rs` first.
  - `Error` is `Clone`, and its size is one pointer.
  - Go returns such errors from body readers. To send an `Error` through `io::Read`/`AsyncRead`, convert it with `io::Error::from(err)`.
  - When you wrap that `io::Error`, the result is the original `Error`. The same is true for an error that has that `io::Error` in its `source()` chain.
  - A Go error type that embeds `errctx.TextError` or `errctx.WrappedError` becomes a small struct that implements `std::error::Error`.
  - Add a constructor that wraps this struct in `errctx::Error` with the same options (`with_status_code`, `with_public_message`, `with_should_report`, `with_prefix`).
  - Where Go uses `errors.As`, match the error type with `Error::downcast_ref`.
- When a Go `Config` has `NewDefaultConfig`, `LoadConfigFromEnv` and `Validate`, it becomes a Rust `Config` with these parts:
  - `impl Default`
  - `Config::load_from_env(env: &imgproxy_env::Env) -> Result<Self>`
  - `Config::validate(&self) -> Result<()>`
- Build `Config` on the descriptors of `imgproxy-env`. The example is `crates/env/tests/config_usage.rs`. Copy its structure.
  - `validate` takes a second argument `env: &Env` only when it calls `DESC.warn(env, "...")`. This call logs the current value.
  - A constructor that validates such a config takes `&Env` as its last argument.
  - Do not pass `&Env` through code that does not warn.
  - `warn` takes no extra fields. A Go warning with fields becomes a direct `tracing::warn!`.
  - Never read the configuration from the process environment directly. `Env` is a snapshot that `main` takes one time. Tests build their own `Env`. Thus no code calls `std::env::set_var`.
- Go `slog` calls become `tracing` macros of the same level.
- Async code runs on `tokio`. HTTP types come from the `http` crate. The server side is `hyper` 1 with `hyper-util` and `http-body-util`. The HTTP client is `reqwest` with `rustls`. Do not add a different HTTP stack or a web framework. Port the Go router and the Go middlewares as they are.
- **Never run libvips work on a tokio worker thread.** libvips keeps per-thread state (the error buffer, `vips_thread_shutdown`). Thus Go pins the OS thread for all of `Processor.ProcessImage` (`runtime.LockOSThread`).
  - In Rust, the synchronous pipeline of one request runs inside one `tokio::task::spawn_blocking` closure.
  - This closure contains the full pipeline, from its start to its end.
  - Do not put `.await` inside this closure.
  - Code in `imgproxy-vips`, `imgproxy-processing` and the image parsers is plain synchronous Rust.
- The same rule applies to the blocking forms of `imgproxy-asyncbuffer` (`wait`, `read_at`, `reader()`). Call them only from blocking threads. Async code uses `wait_async` and `read_at_async`.
- **A variable that selects a feature that is not ported is a startup error. Never ignore such a variable.** This rule applies to a crate that does not port a part of a Go config. Examples of such parts are a cloud storage, a monitoring backend, an error reporter and a secrets source.
  - `load_from_env` of that crate must return an error when one of the variables of that part is set.
  - The error must give the name of the variable.
  - The error must say that the feature is not ported.
- The cancellation of a Go `context.Context` becomes a `tokio_util::sync::CancellationToken` or a dropped future. Use the one that is nearer to the Go code.
- Translate the `_test.go` files of the package into Rust tests. These tests are the acceptance criteria. Give each test a name that a reader can match with the Go name. Copy the fixtures that a test needs from `/Volumes/DATA/imgproxy/testdata` into `crates/<name>/testdata`.
- **The tests of one binary run as parallel threads of one process.** Go runs the tests of a package in sequence.
  - Start libvips in a test only with `imgproxy_vips::init_for_tests()`.
  - Outside the `vips` and `logger` crates, a test must never call `imgproxy_vips::init`, `imgproxy_vips::shutdown` or `imgproxy_logger::init`.
  - A test that changes process-global state (`disable_load_support`, `disable_save_support`, `reset_*_support`, `imgproxy_logger::mute`) must hold a `static Mutex`.
  - Each test of that binary that depends on the same state must hold the same `Mutex`.
- Write a comment only for information that the code does not show. Examples are a difference from Go, an invariant and a libvips quirk.

## Working here as a delegated agent

- Do the work yourself. Do not start subagents.
- Do not use browser tools (`mcp__Claude_Browser__*`, `mcp__claude-in-chrome__*`) or other browser automation.
- Each wait must have a limit. Run a long command with `timeout <sec>`. If a build or a test run can take more than about 5 minutes, start it with `run_in_background`. Then wait for its notification. Builds are slow here because the machine is busy.
- If a step fails two times in the same way, stop. Report what you saw. Do not try a third method silently.
- Write logs and helper scripts only to `/Volumes/DATA/imgproxy-rs/.cache/scratch/<your agent name>/`.
- A crate is complete when all of these conditions are true:
  - Each non-test Go file of its package is ported, or is listed as not ported with the reason.
  - The Go tests have Rust translations.
  - `cargo test -p <crate>` passes.
  - `cargo clippy -p <crate> --all-targets -- -D warnings` completes with no errors and no warnings.
  - The code of the crate has the format of `cargo fmt -p <crate>`.
- The manager reads only your final message. Keep it under 70 lines. Put these items in it:
  1. A table `Go file | Rust module | status`. The status is ported, partial or not ported, with the reason.
  2. The last lines of `cargo test` and `cargo clippy` for each crate.
  3. The public API that other crates will call: the main types and the function signatures.
  4. The differences from the Go behavior, and the items that you are not sure about.
  5. The problems that you found in crates that you do not own.
