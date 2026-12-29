#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autosave;
mod cli;
mod color_wheel;
mod culling;
mod curve_ui;
mod export;
mod face_sync;
mod glass;
mod gui;
mod monitor;
mod gallery;
mod histogram;
mod history;
mod history_panel;
mod loader;
mod look_desk;
mod studio_batch;
mod motion;
mod panel;
mod panels_ui;
mod preset_covers;
mod preset_thumbs;
mod preview;
mod proof;
mod repair_ui;
mod raw_ui;
mod pro_ui;
mod runtime;
mod serve;
mod scopes;
mod series;
mod sidecar;
mod lab;
mod library;
mod noise_proof;
mod studio_ui;
mod fabric_picker;
mod subscription;
mod magpie_image;
mod google_image;
mod gemini_app;
mod theme;
mod user_presets;
mod watch;
mod watermark;
mod widgets;

fn main() -> std::process::ExitCode {
    // Release builds are window applications. Started with arguments they act as console
    // tools, so their output goes to the console they were started from.
    if std::env::args_os().count() > 1 {
        attach_parent_console();
    }
    let code = cli::run();
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let _ = std::io::Write::flush(&mut std::io::stderr());
    code
}

/// Attaches this process to the console of the process that started it, if there is one.
#[cfg(windows)]
fn attach_parent_console() {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    // SAFETY: the call only connects this process to an existing console and has no other
    // effect; when it fails the output simply stays detached.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

#[cfg(not(windows))]
fn attach_parent_console() {}
