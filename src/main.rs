//! butview in a window. What it shows comes from `butview_core::reader`, and
//! what it looks like from the files in `ui`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Mutex, PoisonError};

use butview_core::reader::{Reader, Request};
use butview_core::state_dir;
use serde_json::Value;
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

const USAGE: &str = "\
Read the diffs of a GitButler workspace in a window. Never changes anything.

Usage: butview-desktop [FOLDER]

Opens the repository in this folder, or else the one opened last.
";

/// Runs outside the main thread, so reading never freezes the window.
#[tauri::command(async)]
fn ask(
    request: Request,
    reader: State<'_, Mutex<Reader>>,
    window: WebviewWindow,
) -> Result<Value, String> {
    // One failed answer should not stop every later one.
    let lock = || reader.lock().unwrap_or_else(PoisonError::into_inner);
    if let Request::Colors { load, file } = request {
        // Slow, so the reader is let go of first.
        let painting = lock().painting(load, file);
        return Ok(painting.map_or(Value::Null, |p| p.paint()));
    }
    let names_window = matches!(request, Request::Start | Request::Open { .. });
    let answer = lock().answer(request)?;
    if names_window && let Some(name) = answer["repository"]["name"].as_str() {
        let _ = window.set_title(&format!("{name} · butview"));
    }
    Ok(answer)
}

/// Lets the reader choose a folder. None when they change their mind.
#[tauri::command(async)]
fn pick(app: AppHandle) -> Option<PathBuf> {
    app.dialog()
        .file()
        .set_title("Open a repository")
        .blocking_pick_folder()?
        .into_path()
        .ok()
}

fn main() -> ExitCode {
    let mut reader = Reader::new(state_dir());
    match std::env::args_os().nth(1) {
        Some(arg) if arg == "-h" || arg == "--help" => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(arg) if arg == "-V" || arg == "--version" => {
            println!("butview-desktop {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Some(folder) => {
            if let Err(error) = reader.open(folder.as_ref()) {
                eprintln!("butview-desktop: {error}");
                return ExitCode::FAILURE;
            }
        }
        None => {
            if reader.open(".".as_ref()).is_err() {
                reader.open_latest();
            }
        }
    }
    let result = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Mutex::new(reader))
        .invoke_handler(tauri::generate_handler![ask, pick])
        .run(tauri::generate_context!());
    if let Err(error) = result {
        eprintln!("butview-desktop: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
