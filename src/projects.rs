//! The repositories opened before, and which of them are favorites.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Favorites are always kept, whatever their number.
const KEEP: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub path: PathBuf,
    #[serde(default)]
    pub favorite: bool,
    /// When it was last opened, in seconds since 1970.
    #[serde(default)]
    pub opened: u64,
}

/// Read again each time, so two windows do not undo each other's changes.
pub struct Projects {
    file: Option<PathBuf>,
}

impl Projects {
    /// Without a folder to keep them in, nothing is remembered.
    pub fn new(dir: Option<&Path>) -> Self {
        Self {
            file: dir.map(|dir| dir.join("projects.json")),
        }
    }

    /// Newest first. A folder that is gone stays on file, in case it is on a
    /// drive that comes back, but is not listed.
    pub fn list(&self) -> Vec<Project> {
        let mut all = self.read().unwrap_or_default();
        all.retain(|project| project.path.is_dir());
        all
    }

    pub fn opened(&self, path: &Path) -> Result<(), String> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        self.change(|all| {
            let before = all
                .iter()
                .position(|p| p.path == path)
                .map(|at| all.remove(at));
            all.insert(
                0,
                Project {
                    path: path.to_path_buf(),
                    favorite: before.is_some_and(|p| p.favorite),
                    opened: now.map_or(0, |t| t.as_secs()),
                },
            );
            let mut others = 0;
            all.retain(|project| {
                others += usize::from(!project.favorite);
                project.favorite || others <= KEEP
            });
        })
    }

    pub fn favorite(&self, path: &Path, favorite: bool) -> Result<(), String> {
        self.change(|all| {
            if let Some(project) = all.iter_mut().find(|p| p.path == path) {
                project.favorite = favorite;
            }
        })
    }

    pub fn forget(&self, path: &Path) -> Result<(), String> {
        self.change(|all| all.retain(|project| project.path != path))
    }

    fn read(&self) -> Result<Vec<Project>, String> {
        let Some(file) = &self.file else {
            return Ok(Vec::new());
        };
        match std::fs::read(file) {
            Ok(text) => {
                serde_json::from_slice(&text).map_err(|e| format!("{}: {e}", file.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(format!("{}: {e}", file.display())),
        }
    }

    fn change(&self, change: impl FnOnce(&mut Vec<Project>)) -> Result<(), String> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        // A file that cannot be read is left alone rather than replaced.
        let mut all = self.read()?;
        change(&mut all);
        let write = || -> std::io::Result<()> {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            // Written beside and renamed, so a crash cannot leave half a file.
            let temporary = file.with_extension(format!("tmp{}", std::process::id()));
            std::fs::write(&temporary, serde_json::to_vec_pretty(&all)?)?;
            std::fs::rename(temporary, file)
        };
        write().map_err(|e| format!("Could not save the projects: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("butview-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn project(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::create_dir_all(&path).unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn keeps_favorites_and_the_latest_first() {
        let folder = Folder::new("projects");
        let (a, b) = (folder.project("a"), folder.project("b"));
        let projects = Projects::new(Some(&folder.0));
        projects.opened(&a).unwrap();
        projects.favorite(&a, true).unwrap();
        for n in 0..KEEP + 5 {
            projects
                .opened(&folder.project(&format!("other-{n}")))
                .unwrap();
        }
        projects.opened(&b).unwrap();
        // As another run of the app would see it.
        let list = Projects::new(Some(&folder.0)).list();
        assert_eq!(list.len(), KEEP + 1);
        assert_eq!(list[0].path, b);
        assert!(list.iter().any(|p| p.path == a && p.favorite));
        projects.opened(&a).unwrap();
        assert!(projects.list()[0].favorite);
        projects.forget(&a).unwrap();
        assert!(projects.list().iter().all(|p| p.path != a));
    }

    #[test]
    fn a_folder_that_is_gone_comes_back_with_its_star() {
        let folder = Folder::new("gone");
        let a = folder.project("a");
        let projects = Projects::new(Some(&folder.0));
        projects.opened(&a).unwrap();
        projects.favorite(&a, true).unwrap();
        std::fs::remove_dir(&a).unwrap();
        assert!(projects.list().is_empty());
        projects.opened(&folder.project("b")).unwrap();
        folder.project("a");
        assert!(projects.list()[1].favorite);
    }

    #[test]
    fn a_damaged_file_is_not_replaced() {
        let folder = Folder::new("damaged");
        std::fs::write(folder.0.join("projects.json"), "{ no").unwrap();
        let projects = Projects::new(Some(&folder.0));
        assert!(projects.opened(&folder.project("a")).is_err());
        let text = std::fs::read_to_string(folder.0.join("projects.json"));
        assert_eq!(text.unwrap(), "{ no");
    }
}
