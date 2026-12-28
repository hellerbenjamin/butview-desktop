//! Adds the app to the menu of applications, and a short command to the shell.

use std::path::{Path, PathBuf};
use std::process::Command;

const ICON: &[u8] = include_bytes!("../icons/icon.png");
/// The window says it is called this, which is how it gets its icon.
const NAME: &str = "butview-desktop";
const SHORT: &str = "bv";

fn data_dir() -> Result<PathBuf, String> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))
        .ok_or_else(|| "there is no home folder".into())
}

pub fn install() -> Result<(), String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let data = data_dir()?;
    let icon = data.join(format!("icons/hicolor/512x512/apps/{NAME}.png"));
    write(&icon, ICON)?;
    let entry = data.join(format!("applications/{NAME}.desktop"));
    write(&entry, desktop_entry(&program).as_bytes())?;
    // Menus that watch the folder do without this.
    let _ = Command::new("update-desktop-database")
        .arg(data.join("applications"))
        .output();
    println!("Added butview to your applications: {}", entry.display());

    let short = program.with_file_name(SHORT);
    match std::fs::symlink_metadata(&short) {
        Ok(_) if short.canonicalize().ok() == program.canonicalize().ok() => {}
        Ok(_) => {
            return Err(format!(
                "{} is something else already, so it was left alone",
                short.display()
            ));
        }
        Err(_) => std::os::unix::fs::symlink(&program, &short)
            .map_err(|e| format!("{}: {e}", short.display()))?,
    }
    println!("{SHORT} opens it from a terminal: {}", short.display());
    Ok(())
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let folder = path.parent().unwrap_or(path);
    std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(path, bytes))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn desktop_entry(program: &Path) -> String {
    // Inside quotes these four mean something else, and a percent sign always does.
    let mut quoted = String::new();
    for ch in program.display().to_string().chars() {
        match ch {
            '"' | '`' | '$' => quoted.push_str("\\\\"),
            '\\' => quoted.push_str("\\\\\\"),
            '%' => quoted.push('%'),
            _ => {}
        }
        quoted.push(ch);
    }
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=butview\n\
         GenericName=Diff Viewer\n\
         Comment=Read the diffs of a GitButler workspace\n\
         Exec=\"{quoted}\" %f\n\
         Icon={NAME}\n\
         Terminal=false\n\
         Categories=Development;RevisionControl;\n\
         Keywords=git;gitbutler;diff;review;\n\
         StartupWMClass={NAME}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unusual_folders_are_quoted() {
        let entry = desktop_entry(Path::new("/home/a b/100%/$x/bv"));
        assert!(
            entry.contains("Exec=\"/home/a b/100%%/\\\\$x/bv\" %f\n"),
            "{entry}"
        );
    }
}
