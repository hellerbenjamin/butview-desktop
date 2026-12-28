//! butview in a window. What it shows comes from `reader.rs`, and
//! what it looks like from the files in `ui`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod install;

use std::io::IsTerminal;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Mutex, PoisonError};

use butview_core::state_dir;
use butview_desktop::pulls;
use butview_desktop::reader::{Reader, Request};
use serde_json::{Value, json};
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

const USAGE: &str = "\
Read the diffs of a GitButler workspace in a window. Never changes anything.

Usage: butview-desktop [OPTIONS] [FOLDER]

Opens the repository in this folder, or in the one you are in, or else the one
opened last.

Options:
      --install   Add butview to your applications, and bv as a short command
      --wait      Stay in the terminal until the window is closed
  -h, --help      Show this help
  -V, --version   Show the version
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
    if matches!(request, Request::Pulls) {
        // Waits for GitHub, which nothing else should.
        let root = lock().root().map(Path::to_path_buf);
        return Ok(json!(root.and_then(|root| pulls::read(&root))));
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

/// Starts again without the terminal, which then has its prompt back.
fn detach(root: Option<&Path>) -> std::io::Result<()> {
    // The real path, not the short name: the window gets its icon by it.
    Command::new(std::env::current_exe()?)
        .arg("--wait")
        .args(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(|_| ())
}

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("butview-desktop: {error}");
            ExitCode::FAILURE
        }
    }
}

fn start() -> Result<(), String> {
    let mut folder: Option<PathBuf> = None;
    let mut wait = false;
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("-h" | "--help") => {
                print!("{USAGE}");
                return Ok(());
            }
            Some("-V" | "--version") => {
                println!("butview-desktop {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some("--install") => return install::install(),
            Some("--wait") => wait = true,
            Some(option) if option.starts_with('-') => {
                return Err(format!("unknown option {option}, see --help"));
            }
            _ if folder.is_some() => return Err("only one folder at a time".into()),
            _ => folder = Some(arg.into()),
        }
    }
    let mut reader = Reader::new(state_dir());
    match folder {
        Some(folder) => reader.open(&folder)?,
        None => {
            if reader.open(".".as_ref()).is_err() {
                reader.open_latest();
            }
        }
    }
    if !wait && std::io::stderr().is_terminal() {
        return detach(reader.root()).map_err(|e| e.to_string());
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Mutex::new(reader))
        .invoke_handler(tauri::generate_handler![ask, pick])
        .run(tauri::generate_context!())
        .map_err(|e| e.to_string())
}
