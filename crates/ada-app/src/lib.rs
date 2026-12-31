//! Production native desktop shell. The archived spike is not a dependency.
//! Windows keeps its Win32 FFI isolated in `platform::winapi` (the only module allowed to use
//! `unsafe`, under `cfg(target_os = "windows")`); the rest of the crate stays `deny(unsafe_code)`.
#![deny(unsafe_code)]

pub mod appimage_update;
pub mod assets;
pub mod board;
pub mod brand_glyphs;
pub mod builder;
pub mod chat;
pub mod commands;
pub mod data;
pub mod debug;
pub mod desktop_entry;
pub mod detection;
pub mod diff;
mod engine_lifecycle;
pub mod errands;
pub mod fs_open;
pub mod health;
pub mod local;
pub mod examples_bytes;
mod fonts;
pub mod fs_pick;
mod game;
mod machines;
pub mod instance;
pub mod prompt;
pub mod recap;
pub mod integrations;
pub mod intent;
pub mod jev;
pub mod library;
pub mod locks;
pub mod mcp;
pub(crate) mod mcp_client;
pub mod media;
pub mod media_http;
mod render;
pub mod memory;
pub mod message_context;
pub mod models;
pub mod notes;
mod notify;
mod nsh;
pub mod open_url;
pub mod openui;
mod overrides;
pub mod pair;
pub mod panel;
pub mod patch;
pub mod pdf;
pub mod pipeline;
pub mod platform;
pub mod plugins;
pub mod probes;
pub mod providers;
pub mod quality;
pub mod quota;
pub mod rea_mcp;
pub mod recipe;
pub mod prompt_env;
pub mod runtime_env;
pub mod sculta;
pub mod sessions;
pub mod settings;
pub mod setup;
pub mod snapshot;
mod specialist;
mod splitter;
mod target;
pub mod task_actions;
pub mod task_history;
pub mod task_plan;
pub(crate) mod terminal;
mod theme;
pub mod tooling;
pub mod tools;
mod tray;
mod ui;
pub mod usage;
pub mod view_tools;
pub mod watch;
pub mod wave4;
pub mod window;
pub mod work;
pub mod workspace;
pub mod zword_mcp;

/// The full describe this binary was built from (`v0.1.0-rc.5-2-g725bf07` when the package set it,
/// the crate version otherwise). It is what About shows as the installed build. Both values come
/// from `build.rs`, so they are baked into the binary.
pub fn build_tag() -> &'static str {
    env!("ADA_BUILD_TAG")
}

/// The tag this binary was built from, without the commits after it (`v0.1.0-rc.5`).
pub fn build_version() -> &'static str {
    env!("ADA_BUILD_VERSION")
}

pub fn run() {
    // One channel per data directory decides who is the running instance (`crate::instance`): the
    // launcher's desktop actions (`[Desktop Action Open]` / `[Desktop Action Quit]`) run this same
    // binary as `--open` / `--quit`, and any further launch is a request to the instance already
    // running instead of a second shell. The channel is a socket in the data directory, so it
    // works with no tray, no panel and no session bus — the paths this used to lose.
    let data_dir = ada_store::data_dir_from_env();
    match std::env::args().nth(1).as_deref() {
        Some("--quit") => {
            let forwarded = data_dir
                .as_ref()
                .is_ok_and(|dir| instance::send(dir, instance::Message::Quit));
            if !forwarded {
                eprintln!("ADA: --quit: no instance answered on the data directory socket");
                // An instance from before the socket, or a data directory that cannot be
                // resolved: the bus control object is still there for it.
                let _ = tray::quit_running();
            }
            return;
        }
        Some("--open") => {
            let forwarded = data_dir
                .as_ref()
                .is_ok_and(|dir| instance::send(dir, instance::Message::Open));
            if forwarded || tray::open_running() {
                return;
            }
        }
        // No argument is a launch, and a launch of a data directory that already has an owner is
        // that owner's `open`: the second one forwards and exits without a window.
        _ => {
            if data_dir
                .as_ref()
                .is_ok_and(|dir| instance::send(dir, instance::Message::Open))
            {
                eprintln!("ADA: another instance owns this data directory; open forwarded");
                return;
            }
        }
    }
    let started = std::time::Instant::now();
    let data_dir = match data_dir {
        Ok(path) => path,
        Err(error) => {
            eprintln!("Cannot resolve ADA data directory: {error}");
            return;
        }
    };
    // The socket is bound before the window exists, so a launch that arrives while this
    // one is still starting is queued and answered by the shell once it is there.
    let instance = match instance::claim(&data_dir) {
        instance::Claim::Primary(channel) => Some(channel),
        instance::Claim::Secondary => {
            eprintln!("ADA: another instance owns this data directory; open forwarded");
            return;
        }
        instance::Claim::Unreachable(reason) => {
            eprintln!(
                "ADA: another instance owns this data directory and cannot be reached or is incompatible: {reason}"
            );
            std::process::exit(1);
        }
        instance::Claim::Unavailable(why) => {
            eprintln!("ADA: instance channel unavailable: {why}");
            None
        }
    };
    let data = data::AppData::load(data_dir);
    debug::start(data.data_dir.clone());
    if data.store.is_none() {
        debug::event(
            debug::Subsystem::Store,
            debug::Level::Error,
            debug::Event::StartupFailed,
        );
    }
    let settings = data.effective_settings();
    let look = theme::Look::from_startup_settings(&settings);
    theme::apply(&look);
    eprintln!(
        "ADA data: projects={} tasks={} assets={} schema={:?}; {}",
        data.projects.len(),
        data.tasks.len(),
        data.catalog.assets.len(),
        data.schema_version,
        data.import
    );
    eprintln!(
        "ADA keyring: {}; available={}; error={:?}",
        data.providers.status.backend.label(),
        data.providers.status.available,
        data.providers.status.error
    );
    for notice in &data.notices {
        eprintln!("ADA: {notice}");
    }

    platform::host::run(platform::host::Startup {
        data,
        instance,
        look,
        settings,
        started,
    });
}
