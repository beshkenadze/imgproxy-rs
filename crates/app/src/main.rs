//! Port of `cli/main.go`.

mod cli;
mod healthcheck;

use std::env::args_os;
use std::panic;
use std::process::exit;
use std::thread;
use std::time::Duration;

use cli::Outcome;
use imgproxy_app::{Config, Imgproxy};
use imgproxy_base::VERSION;
use imgproxy_base::context::Context;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use imgproxy_logger as logger;
use tokio::runtime::Builder;
use tokio::signal::unix::{SignalKind, signal};
use tokio_util::sync::CancellationToken;

const RUNTIME_THREAD_NAME: &str = "imgproxy-runtime";

fn main() {
    let args: Vec<String> = args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();

    let result = match cli::parse(&args) {
        Outcome::Run => run(),
        Outcome::Version => {
            println!("{VERSION}");
            Ok(())
        }
        Outcome::Health => match healthcheck::healthcheck(&Env::from_process()) {
            Ok(true) => Ok(()),
            Ok(false) => exit(1),
            Err(err) => Err(err),
        },
        Outcome::Help(text) => {
            print!("{text}");
            Ok(())
        }
        Outcome::IncorrectUsage { message, usage } => {
            eprintln!("Incorrect Usage: {message}\n");
            print!("{usage}");
            Err(Error::text(message))
        }
        Outcome::NoHelpTopic(name) => {
            eprintln!("No help topic for '{name}'");
            exit(3)
        }
    };

    if let Err(err) = result {
        logger::fatal(err.to_string(), Vec::new());
    }
}

/// Starts the imgproxy server and waits until it stops.
fn run() -> Result<()> {
    silence_recovered_panics();

    let mut env = Env::from_process();
    imgproxy_app::init(&mut env)?;

    let result = serve(&env);
    imgproxy_app::shutdown();
    result
}

fn serve(env: &Env) -> Result<()> {
    let config = Config::load_from_env(env)?;

    let runtime = Builder::new_multi_thread()
        .enable_all()
        .thread_name(RUNTIME_THREAD_NAME)
        .max_blocking_threads(max_blocking_threads(config.workers.workers_number))
        .build()?;

    let result = runtime.block_on(async {
        let ctx = Context::new(CancellationToken::new());
        cancel_on_signal(ctx.token().clone())?;

        let instance = Imgproxy::new(&ctx, config, env).await?;
        let result = instance.start_server(&ctx, None).await;
        instance.close().await;
        result
    });

    // Nothing runs here after a graceful stop. If the stop timed out, a drop of
    // the runtime would wait for the image processing without a limit.
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}

/// Every worker holds a blocking thread while it processes an image, and may
/// wait there for a file that `tokio` reads on another blocking thread.
fn max_blocking_threads(workers: i64) -> usize {
    const TOKIO_DEFAULT: usize = 512;
    const MAX: usize = 1 << 16;

    usize::try_from(workers)
        .unwrap_or_default()
        .saturating_add(TOKIO_DEFAULT)
        .min(MAX)
}

/// Later signals do nothing, as in Go: `tokio` keeps its handlers.
fn cancel_on_signal(cancel: CancellationToken) -> Result<()> {
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;

    tokio::spawn(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
        cancel.cancel();
    });
    Ok(())
}

/// The server catches the panics on the threads of the runtime and logs them.
/// The default hook would print them once more.
fn silence_recovered_panics() {
    let default_hook = panic::take_hook();

    panic::set_hook(Box::new(move |info| {
        if thread::current().name() != Some(RUNTIME_THREAD_NAME) {
            default_hook(info);
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocking_threads() {
        assert_eq!(max_blocking_threads(-1), 512);
        assert_eq!(max_blocking_threads(8), 520);
        assert_eq!(max_blocking_threads(i64::MAX), 1 << 16);
    }
}
