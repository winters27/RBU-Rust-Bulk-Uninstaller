#![forbid(unsafe_code)]

mod cli;
mod commands;
mod context;
mod exit;
mod output;

use std::process::ExitCode;

use clap::Parser;

use crate::cli::Cli;
use crate::context::Context;
use crate::exit::ExitStatus;

/// Opt-in tracing: silent unless `RUST_LOG` is set. Logs go to stderr so
/// `--json` output on stdout stays clean.
fn init_tracing() {
    let Some(raw) = std::env::var("RUST_LOG").ok() else {
        return;
    };
    use tracing_subscriber::filter::{LevelFilter, Targets};
    use tracing_subscriber::prelude::*;

    let mut filter = Targets::new().with_default(LevelFilter::ERROR);
    for directive in raw
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        if let Ok(level) = directive.parse::<LevelFilter>() {
            filter = filter.with_default(level);
        } else if let Ok(parsed) = directive.parse::<Targets>() {
            filter.extend(parsed);
        }
    }
    let _ = tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE),
        )
        .with(filter)
        .try_init();
}

fn main() -> ExitCode {
    init_tracing();
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let code = error.exit_code();
            let _ = error.print();
            return ExitCode::from(code as u8);
        }
    };
    if !matches!(&cli.command, cli::Command::SelfClean(_)) {
        // `self-clean --dry-run` must not mutate anything, including staging.
        let _ = rbu_win32::cleanup_stale_update_temp();
    }

    let context = Context::new(cli.verify_signatures);
    for (folder, error) in &context.known_folder_failures {
        eprintln!(
            "warning: could not resolve {:?} known folder: {}",
            folder, error.message
        );
    }

    match commands::run(cli.command, &context) {
        Ok(status) => ExitCode::from(status.code()),
        Err(error) => {
            if error.usage {
                eprintln!("error: {}", error.message);
                ExitCode::from(ExitStatus::Usage.code())
            } else if error.json {
                let text = format!("{}\n", serde_json::json!({ "error": error.message }));
                let _ = output::print_text(&text);
                ExitCode::from(ExitStatus::Failure.code())
            } else {
                eprintln!("error: {}", error.message);
                ExitCode::from(ExitStatus::Failure.code())
            }
        }
    }
}
