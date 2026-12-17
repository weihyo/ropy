//! Ropy - A clipboard manager built with Rust and GPUI.

// Configure the application to run without a console window on Windows in release mode
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Isolated developer benchmark entry point.
pub mod benchmark;

/// Application lifecycle orchestration.
pub mod app;
/// Clipboard capture, normalization, and write-back.
pub mod clipboard;
/// User configuration loading and persistence.
pub mod config;
/// Shared application constants.
pub mod constants;
/// Developer-only interactive demo and startup guard.
pub mod demo;
/// GPUI windowing, rendering, and interaction.
pub mod gui;
rust_i18n::i18n!("assets/locales", fallback = "en");
#[cfg(target_os = "linux")]
pub mod linux;
/// Persistent clipboard storage and query logic.
pub use ropy_core::repository;
/// Update checking and installation flows.
pub mod updater;
/// Cross-cutting utility helpers.
pub mod utils;

/// Isolated promotional renders and lossless screenshot composition.
pub mod promo;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if demo::try_run(&args).map_err(|error| error.to_string())? {
        return Ok(());
    }

    if let Some(ready) = benchmark::parse(&args)? {
        benchmark::run(ready)?;
        return Ok(());
    }

    if let Some(command) = promo::PromoCommand::parse(&args)? {
        command.run()?;
        return Ok(());
    }

    if utils::logging::with_stderr_logging(updater::transaction::handle_startup)? {
        return Ok(());
    }

    let logging_guard = utils::init_logging();

    // Ensure single instance on Windows
    #[cfg(target_os = "windows")]
    if !utils::ensure_single_instance() {
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    let Some(instance) = linux::Instance::start(args.iter().any(|arg| arg == "--show"))? else {
        return Ok(());
    };

    app::launch(
        logging_guard,
        #[cfg(target_os = "linux")]
        instance,
    );
    Ok(())
}
