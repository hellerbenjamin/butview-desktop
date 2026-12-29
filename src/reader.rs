//! A workspace being read, as questions and answers an app can send as JSON.
//! The desktop app is only a window on top of this.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::thread;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use similar::{Algorithm, DiffOp, capture_diff_slices};

use crate::projects::{Project, Projects};
use crate::pulls;
use butview_core::diff::{self, FileDiff, Fnv, Kind, LARGE_FILE, Line, Status};
use butview_core::git::{self, Options, Result, Side, Spec};
use butview_core::highlight::{Class, Classifier, Colors, FileColors};
use butview_core::lanes::Lanes;
use butview_core::source::{self, Checks, Icon, Source};
use butview_core::tree;
use butview_core::viewed::Viewed;

#[derive(Debug, Deserialize)]
#[serde(tag = "ask", rename_all = "camelCase")]
pub enum Request {
    /// Which repository is open, and which are known.
    Start,
    Open {
        path: PathBuf,
    },
    Favorite {
        path: PathBuf,
        favorite: bool,
    },
    /// Leaves a project out of the list until it is opened again.
    Forget {
        path: PathBuf,
    },
    /// Branches, commits and worktrees, read again.
    Workspace,
    /// The pull request of each branch, null when GitHub cannot be asked.
    Pulls,
    /// The diff of one row of the workspace.
    #[serde(rename_all = "camelCase")]
    Diff {
        key: String,
        context: u32,
        ignore_whitespace: bool,
    },
    /// The hunks of a file of the last diff, with syntax colors.
    Colors {
        load: u64,
        file: usize,
    },
    Viewed {
        load: u64,
        file: usize,
        viewed: bool,
    },
    /// Whether anything changed since the workspace was last read.
    Changed,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RowView<'a> {
    /// Names the row for as long as it stays the same thing.
    key: String,
    icon: &'static str,
    title: &'a str,
    detail: &'a str,
    checks: Option<&'static str>,
    lane: Option<usize>,
    readable: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FileView<'a> {
    path: &'a str,
    dir: &'a str,
    name: &'a str,
    old_path: Option<&'a str>,
    status: &'static str,
    added: usize,
    removed: usize,
    notes: Vec<&'a str>,
    viewed: bool,
    /// Why it starts folded, when nobody marked it as viewed.
    folded: Option<&'static str>,
    lines: usize,
    hunks: Vec<HunkView<'a>>,
}

#[derive(Serialize)]
struct HunkView<'a> {
    /// Unchanged lines left out above.
    gap: u32,
    section: &'a str,
    lines: Vec<LineView<'a>>,
    /// Which lines go beside each other.
    pairs: Vec<(Option<usize>, Option<usize>)>,
}

#[derive(Serialize)]
struct LineView<'a> {
    kind: &'static str,
    old: Option<u32>,
    new: Option<u32>,
    /// The indentation before, when that is all that changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    was: Option<&'a str>,
    /// Text, what it is, and whether it is what changed.
    parts: Vec<(&'a str, Class, bool)>,
}

/// A commit message, ready to be read as text.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Message {
    /// Lines wrapped by hand are joined again, except in lists and code.
    pub paragraphs: Vec<String>,
    pub trailers: Vec<String>,
}

/// A file waiting for its syntax colors.
pub struct Painting {
    file: FileDiff,
    old: Side,
    new: Side,
    classifier: Arc<LazyLock<Classifier>>,
}

impl Painting {
    /// The first file of a language takes about a second.
    pub fn paint(&self) -> Value {
        let colors = self.classifier.file(&self.file, &self.old, &self.new);
        json!(hunks(&self.file, &colors))
    }
}

pub struct Reader {
    root: Option<PathBuf>,
    projects: Projects,
    viewed: Viewed,
    lanes: Lanes,
    classifier: Arc<LazyLock<Classifier>>,
    sources: Vec<Source>,
    selected: Option<Source>,
    /// Counts diffs, so an answer about an earlier one is never mixed in.
    load: u64,
    files: Vec<FileDiff>,
    old: Side,
    new: Side,
    stamp: u64,
}

impl Reader {
    /// `state` is where viewed marks and the list of projects are kept.
    pub fn new(state: Option<PathBuf>) -> Self {
        let classifier = Arc::new(LazyLock::new(Classifier::new as fn() -> Classifier));
        // Ready by the time the first diff is on screen.
        let early = classifier.clone();
        thread::spawn(move || {
            LazyLock::force(&early);
        });
        Self {
            root: None,
            projects: Projects::new(state.as_deref()),
            viewed: Viewed::load(state),
            lanes: Lanes::default(),
            classifier,
            sources: Vec::new(),
            selected: None,
            load: 0,
            files: Vec::new(),
            old: Side::None,
            new: Side::None,
            stamp: 0,
        }
    }

    pub fn answer(&mut self, request: Request) -> Result<Value> {
        match request {
            Request::Start => Ok(self.start()),
            Request::Open { path } => {
                self.open(&path)?;
                Ok(self.start())
            }
            Request::Favorite { path, favorite } => {
                self.projects.favorite(&path, favorite)?;
                Ok(self.start())
            }
            Request::Forget { path } => {
                self.projects.forget(&path)?;
                Ok(self.start())
            }
            Request::Workspace => self.workspace(),
            Request::Pulls => Ok(json!(self.root().and_then(pulls::read))),
            Request::Diff {
                key,
                context,
                ignore_whitespace,
            } => self.diff(
                &key,
                Options {
                    context,
                    ignore_whitespace,
                },
            ),
            Request::Colors { load, file } => {
                Ok(self.painting(load, file).map_or(Value::Null, |p| p.paint()))
            }
            Request::Viewed { load, file, viewed } => {
                let Some(file) = self.files.get(file).filter(|_| load == self.load) else {
                    return Err("The diff changed, try again".into());
                };
                self.viewed
                    .set(file, viewed)
                    .map_err(|e| format!("Could not save the viewed mark: {e}"))?;
                Ok(Value::Null)
            }
            Request::Changed => Ok(json!(
                self.root.is_some() && self.read_stamp() != self.stamp
            )),
        }
    }

    pub fn open(&mut self, path: &Path) -> Result<()> {
        let root = git::root(path)?;
        // Not being able to remember it is no reason not to show it.
        let _ = self.projects.opened(&root);
        self.root = Some(root);
        self.lanes = Lanes::default();
        self.sources.clear();
        self.selected = None;
        self.files.clear();
        self.load += 1;
        Ok(())
    }

    /// The repository read last, for when the app is not started inside one.
    pub fn open_latest(&mut self) {
        for project in self.projects.list() {
            if self.open(&project.path).is_ok() {
                return;
            }
        }
    }

    fn start(&self) -> Value {
        let home = std::env::var("HOME").unwrap_or_default();
        let describe = |project: &Project| {
            let full = project.path.display().to_string();
            let short = match full.strip_prefix(&home) {
                Some(rest) if !home.is_empty() && rest.starts_with('/') => format!("~{rest}"),
                _ => full.clone(),
            };
            let name = project.path.file_name().unwrap_or(project.path.as_os_str());
            json!({
                "path": full,
                "short": short,
                "name": name.to_string_lossy(),
                "favorite": project.favorite,
                "opened": project.opened,
            })
        };
        let projects = self.projects.list();
        let open = self.root.as_ref().map(|root| {
            let known = projects.iter().find(|project| project.path == *root);
            describe(&known.cloned().unwrap_or(Project {
                path: root.clone(),
                favorite: false,
                opened: 0,
            }))
        });
        json!({
            "repository": open,
            "projects": projects.iter().map(describe).collect::<Vec<_>>(),
        })
    }

    /// The repository on screen.
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    fn workspace(&mut self) -> Result<Value> {
        let root = self.root.clone().ok_or("No repository is open")?;
        // Taken first: a change while reading is then seen the next time.
        self.stamp = self.read_stamp();
        let workspace = source::discover(&root, false);
        self.sources = workspace.sources;
        self.lanes.update(&self.sources);
        let selected = match &self.selected {
            Some(before) => again(&self.sources, before),
            None => None,
        }
        .or_else(|| self.first(&root));
        self.selected = selected.map(|index| self.sources[index].clone());

        let rows: Vec<RowView> = self
            .sources
            .iter()
            .map(|source| RowView {
                key: key(source),
                icon: icon(source.icon),
                title: &source.title,
                detail: &source.detail,
                checks: source.checks.map(|checks| match checks {
                    Checks::Failing => "failing",
                    Checks::Pending => "pending",
                    Checks::Passing => "passing",
                }),
                lane: self.lanes.get(source),
                readable: source.spec.is_some(),
            })
            .collect();
        Ok(json!({
            "rows": rows,
            "selected": self.selected.as_ref().map(key),
            "gitbutler": workspace.gitbutler,
            "base": workspace.base,
            "warning": workspace.warning,
        }))
    }

    /// Uncommitted work, or the first branch when there is none.
    fn first(&self, root: &Path) -> Option<usize> {
        let options = Options {
            context: 0,
            ignore_whitespace: false,
        };
        let mut readable = (0..self.sources.len()).filter(|&i| self.sources[i].spec.is_some());
        let first = readable.next()?;
        let empty = self.sources[first]
            .spec
            .as_ref()
            .and_then(|spec| git::load(root, spec, options).ok())
            .is_none_or(|loaded| loaded.files.is_empty());
        Some(if empty {
            readable.next().unwrap_or(first)
        } else {
            first
        })
    }

    fn diff(&mut self, wanted: &str, options: Options) -> Result<Value> {
        let root = self.root.clone().ok_or("No repository is open")?;
        let source = self
            .sources
            .iter()
            .find(|source| source.spec.is_some() && key(source) == wanted)
            .cloned()
            .ok_or("That is not in the workspace any more")?;
        let Some(spec) = &source.spec else {
            return Err("There is nothing to read there".into());
        };
        let loaded = git::load(&root, spec, options)?;
        self.load += 1;
        self.files = loaded.files;
        self.old = loaded.old;
        self.new = loaded.new;

        let files: Vec<FileView> = self.files.iter().map(|file| self.file(file)).collect();
        let answer = json!({
            "load": self.load,
            "key": wanted,
            "title": title(&source),
            "about": about(&source),
            "message": message(&source),
            "files": files,
        });
        self.selected = Some(source);
        Ok(answer)
    }

    fn file<'a>(&self, file: &'a FileDiff) -> FileView<'a> {
        let (dir, name) = tree::split(&file.path);
        let mut notes: Vec<&str> = file.notes.iter().map(String::as_str).collect();
        if file.hunks.is_empty() && file.notes.is_empty() {
            notes.push(if file.old_path.is_some() {
                "Renamed without changes"
            } else {
                "No lines changed"
            });
        }
        let folded = if diff::generated(&file.path) {
            Some("Generated file")
        } else if file.line_count() > LARGE_FILE {
            Some("Large diff")
        } else {
            None
        };
        FileView {
            path: &file.path,
            dir,
            name,
            old_path: file.old_path.as_deref(),
            status: match file.status {
                Status::Added => "added",
                Status::Deleted => "deleted",
                Status::Modified => "modified",
                Status::Renamed => "renamed",
            },
            added: file.added,
            removed: file.removed,
            notes,
            viewed: self.viewed.contains(file),
            folded,
            lines: file.line_count(),
            hunks: hunks(file, &FileColors::default()),
        }
    }

    /// Everything needed to color a file, so that can be done while the reader
    /// answers something else. None when the diff is not on screen any more.
    pub fn painting(&self, load: u64, file: usize) -> Option<Painting> {
        Some(Painting {
            file: self.files.get(file).filter(|_| load == self.load)?.clone(),
            old: self.old.clone(),
            new: self.new.clone(),
            classifier: self.classifier.clone(),
        })
    }

    /// Changes whenever a branch moves or a file is saved.
    fn read_stamp(&self) -> u64 {
        let mut hash = Fnv::new();
        let Some(root) = &self.root else {
            return hash.0;
        };
        let refs = ["for-each-ref", "--format=%(refname) %(objectname)"];
        hash.write(git::run(root, &refs).unwrap_or_default().as_bytes());
        let mut checkouts = vec![root.as_path()];
        // A worktree is only watched while it is the one being read.
        if let Some(Spec::Uncommitted(dir)) = self.selected.as_ref().and_then(|s| s.spec.as_ref())
            && dir != root
        {
            checkouts.push(dir);
        }
        for dir in checkouts {
            hash.write(
                git::run(dir, &["rev-parse", "HEAD"])
                    .unwrap_or_default()
                    .as_bytes(),
            );
            let status = ["status", "--porcelain", "-z", "--untracked-files=all"];
            let status = git::run(dir, &status).unwrap_or_default();
            hash.write(status.as_bytes());
            for path in status.split('\0').filter_map(|record| record.get(3..)) {
                let Ok(meta) = std::fs::symlink_metadata(dir.join(path)) else {
                    continue;
                };
                hash.write(&meta.len().to_le_bytes());
                let saved = meta.modified().ok();
                let saved = saved.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
                hash.write(&saved.map_or(0, |t| t.as_nanos()).to_le_bytes());
            }
        }
        hash.0
    }
}

/// Finds what was being read in a list that was read again.
fn again(sources: &[Source], before: &Source) -> Option<usize> {
    let same = |s: &Source| s.spec.is_some() && s.icon == before.icon;
    let wanted = key(before);
    sources
        .iter()
        .position(|s| same(s) && key(s) == wanted)
        // Amending gives a commit a new id, so fall back to its title.
        .or_else(|| {
            sources
                .iter()
                .position(|s| same(s) && s.title == before.title && s.lane == before.lane)
        })
}

fn icon(icon: Icon) -> &'static str {
    match icon {
        Icon::Heading => "heading",
        Icon::Gap => "gap",
        Icon::Note => "note",
        Icon::Empties => "empties",
        Icon::Empty => "empty",
        Icon::Uncommitted => "uncommitted",
        Icon::All => "all",
        Icon::Branch => "branch",
        Icon::Commit => "commit",
        Icon::Conflict => "conflict",
    }
}

fn key(source: &Source) -> String {
    match &source.spec {
        // The same commit can be in two branches.
        Some(Spec::Commit(id)) => {
            format!("commit:{id}:{}", source.lane.as_deref().unwrap_or_default())
        }
        Some(Spec::Uncommitted(dir)) => format!("uncommitted:{}", dir.display()),
        _ => format!("{}:{}", icon(source.icon), source.title),
    }
}

fn title(source: &Source) -> &str {
    match source.icon {
        Icon::Uncommitted => "Uncommitted changes",
        _ => &source.title,
    }
}

fn about(source: &Source) -> String {
    match (source.icon, &source.lane) {
        (Icon::Uncommitted, None) => "Not committed yet".into(),
        (Icon::Commit | Icon::Conflict, Some(lane)) => {
            let who = source.message.lines().last().unwrap_or_default();
            format!("{who} · in {lane}")
        }
        (Icon::Branch, _) if !source.detail.is_empty() => {
            format!("{} · {}", source.about(), source.detail)
        }
        (Icon::All, _) => String::new(),
        _ => source.about(),
    }
}

fn message(source: &Source) -> Message {
    match source.icon {
        Icon::Commit | Icon::Conflict => {
            // The subject is the title, and author, day and id are the last line.
            let text = source.message.trim_end();
            let text = text.rsplit_once('\n').map_or("", |(text, _)| text);
            read_message(text.split_once('\n').map_or("", |(_, body)| body))
        }
        Icon::Branch => Message {
            paragraphs: {
                let subjects: Vec<&str> = source
                    .message
                    .lines()
                    .filter(|line| line.starts_with("• "))
                    .collect();
                // One commit says nothing the reader does not see beside it.
                (subjects.len() > 1)
                    .then(|| subjects.join("\n"))
                    .into_iter()
                    .collect()
            },
            ..Message::default()
        },
        Icon::All => Message {
            paragraphs: vec![source.message.clone()],
            ..Message::default()
        },
        _ => Message::default(),
    }
}

pub fn read_message(body: &str) -> Message {
    let body = body.replace("\r\n", "\n");
    let mut blocks: Vec<Vec<&str>> = vec![Vec::new()];
    for line in body.lines() {
        if line.trim().is_empty() {
            blocks.push(Vec::new());
        } else if let Some(block) = blocks.last_mut() {
            block.push(line);
        }
    }
    blocks.retain(|block| !block.is_empty());
    let is_trailer = |line: &&str| {
        line.split_once(": ").is_some_and(|(name, value)| {
            !value.trim().is_empty()
                && name.contains('-')
                && name.chars().all(|c| c.is_alphanumeric() || c == '-')
        })
    };
    let trailers = match blocks.pop_if(|block| block.iter().all(is_trailer)) {
        Some(block) => block.into_iter().map(str::to_string).collect(),
        None => Vec::new(),
    };
    Message {
        paragraphs: blocks.iter().map(|block| join_lines(block)).collect(),
        trailers,
    }
}

fn join_lines(lines: &[&str]) -> String {
    let own_line = |line: &str| {
        let text = line.trim_start();
        let numbered = text.split_once(['.', ')']).is_some_and(|(n, rest)| {
            !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) && rest.starts_with(' ')
        });
        line.starts_with("    ")
            || line.starts_with('\t')
            || numbered
            || ["- ", "* ", "• ", "+ ", "> ", "| ", "#", "```"]
                .iter()
                .any(|mark| text.starts_with(mark))
    };
    let mut out = String::new();
    for line in lines {
        if own_line(line) {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(line.trim_end());
        } else {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(line.trim());
        }
    }
    out
}

fn hunks<'a>(file: &'a FileDiff, colors: &FileColors<Class>) -> Vec<HunkView<'a>> {
    let mut read = 0;
    file.hunks
        .iter()
        .map(|hunk| {
            // The old side counts what is left out, or the new one if it is all new.
            let first = hunk.lines.iter().find_map(|line| line.old);
            let gap = match first {
                Some(first) => first.saturating_sub(read + 1),
                None => 0,
            };
            read = hunk
                .lines
                .iter()
                .rev()
                .find_map(|line| line.old)
                .unwrap_or(read);
            let rows = rows(&hunk.lines);
            let lines: Vec<Line> = rows.iter().map(Row::line).collect();
            let marks = diff::emphasis(&lines);
            HunkView {
                gap,
                section: &hunk.section,
                lines: rows
                    .iter()
                    .zip(&marks)
                    .map(|(row, marks)| match row {
                        Row::Line(line) => line_view(line, marks, colors),
                        Row::Indented(old, new) => {
                            let indent = 0..indentation(&new.text).len();
                            LineView {
                                kind: "indent",
                                old: old.old,
                                was: Some(indentation(&old.text)),
                                ..line_view(new, std::slice::from_ref(&indent), colors)
                            }
                        }
                    })
                    .collect(),
                pairs: diff::pair_lines(&lines),
            }
        })
        .collect()
}

/// More lines than this on both sides are not searched for indented ones.
const LARGE_CHANGE: usize = 2000;

/// One line of a hunk as it is shown.
enum Row<'a> {
    Line(&'a Line),
    /// Removed and added again with only its indentation changed.
    Indented(&'a Line, &'a Line),
}

impl Row<'_> {
    /// An indented line counts as unchanged, so the lines around it are only
    /// compared with each other.
    fn line(&self) -> Line {
        match self {
            Row::Line(line) => (*line).clone(),
            Row::Indented(old, new) => Line {
                kind: Kind::Context,
                old: old.old,
                ..(*new).clone()
            },
        }
    }
}

fn indentation(text: &str) -> &str {
    &text[..text.len() - text.trim_start().len()]
}

/// Joins the lines that were only indented, as when code is wrapped in a block,
/// so what really changed stands out.
fn rows(lines: &[Line]) -> Vec<Row<'_>> {
    let mut rows = Vec::with_capacity(lines.len());
    let mut rest = lines;
    while let Some(first) = rest.first() {
        if first.kind == Kind::Context {
            rows.push(Row::Line(first));
            rest = &rest[1..];
            continue;
        }
        let run = |lines: &[Line], kind| lines.iter().take_while(|l| l.kind == kind).count();
        let (old, after) = rest.split_at(run(rest, Kind::Del));
        let (new, after) = after.split_at(run(after, Kind::Add));
        rest = after;
        let (mut i, mut j) = (0, 0);
        for (a, b) in indented(old, new) {
            rows.extend(old[i..a].iter().chain(&new[j..b]).map(Row::Line));
            rows.push(Row::Indented(&old[a], &new[b]));
            (i, j) = (a + 1, b + 1);
        }
        rows.extend(old[i..].iter().chain(&new[j..]).map(Row::Line));
    }
    rows
}

/// Which removed line is which added line with other indentation, in order.
fn indented(old: &[Line], new: &[Line]) -> Vec<(usize, usize)> {
    if old.len().min(new.len()) > LARGE_CHANGE {
        return Vec::new();
    }
    let text = |lines: &[Line]| -> Vec<String> {
        lines.iter().map(|l| l.text.trim_start().into()).collect()
    };
    let (a, b) = (text(old), text(new));
    let mut found = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, &a, &b) {
        let DiffOp::Equal {
            old_index,
            new_index,
            len,
        } = op
        else {
            continue;
        };
        // A lone bracket is found anywhere, and says nothing.
        if !a[old_index..old_index + len]
            .iter()
            .any(|text| text.contains(char::is_alphanumeric))
        {
            continue;
        }
        found.extend(
            (0..len)
                .map(|n| (old_index + n, new_index + n))
                // The same text again differs in a way that is not shown, like
                // the end of the file. Blank lines have no indentation.
                .filter(|&(i, j)| old[i].text != new[j].text && !a[i].is_empty()),
        );
    }
    found
}

fn line_view<'a>(
    line: &'a Line,
    marks: &[Range<usize>],
    colors: &FileColors<Class>,
) -> LineView<'a> {
    let (kind, colors): (_, Option<&Colors<Class>>) = match line.kind {
        Kind::Del => ("del", line.old.and_then(|n| colors.old.get(&n))),
        Kind::Add => ("add", line.new.and_then(|n| colors.new.get(&n))),
        Kind::Context => ("same", line.new.and_then(|n| colors.new.get(&n))),
    };
    let colors = colors.map_or(&[][..], Vec::as_slice);
    LineView {
        kind,
        old: line.old,
        new: line.new,
        was: None,
        parts: diff::pieces(&(0..line.text.len()), colors, marks, Class::Plain)
            .into_iter()
            .map(|(bytes, class, marked)| (&line.text[bytes], class, marked))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// A repository of its own, removed again when the test ends.
    struct Repository(PathBuf);

    impl Repository {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("butview-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let repository = Self(dir);
            repository.git(&["init", "-q", "-b", "main"]);
            repository.save("a.ts", "const one = 1\nconst two = 2\n");
            repository.commit("Start");
            repository.git(&["switch", "-q", "-c", "topic"]);
            repository.save("a.ts", "const one = 1\nconst two = 3\n");
            repository.commit("Change two\n\nIt was\nwrong.\n\nCo-Authored-By: Someone <a@b.c>");
            repository
        }

        fn git(&self, args: &[&str]) {
            let done = Command::new("git")
                .arg("-C")
                .arg(&self.0)
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(done.status.success(), "git {args:?}: {done:?}");
        }

        fn save(&self, path: &str, text: &str) {
            std::fs::write(self.0.join(path), text).unwrap();
        }

        fn commit(&self, message: &str) {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", message]);
        }

        fn reader(&self) -> Reader {
            let mut reader = Reader::new(None);
            reader.open(&self.0).unwrap();
            reader
        }
    }

    impl Drop for Repository {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn ask(reader: &mut Reader, request: Value) -> Value {
        reader
            .answer(serde_json::from_value(request).unwrap())
            .unwrap()
    }

    fn read(reader: &mut Reader, key: &Value) -> Value {
        ask(
            reader,
            json!({ "ask": "diff", "key": key, "context": 3, "ignoreWhitespace": false }),
        )
    }

    fn row(workspace: &Value, icon: &str) -> Value {
        let rows = workspace["rows"].as_array().unwrap();
        rows.iter().find(|r| r["icon"] == icon).unwrap()["key"].clone()
    }

    #[test]
    fn opens_on_the_branch_when_nothing_is_uncommitted() {
        let repository = Repository::new("first");
        let mut reader = repository.reader();
        let workspace = ask(&mut reader, json!({ "ask": "workspace" }));
        assert_eq!(workspace["selected"], "branch:topic");
        repository.save("new.ts", "export {}\n");
        let workspace = ask(&mut repository.reader(), json!({ "ask": "workspace" }));
        assert_eq!(workspace["selected"], row(&workspace, "uncommitted"));
    }

    #[test]
    fn reads_a_commit_with_colors_and_changed_words() {
        let repository = Repository::new("commit");
        let mut reader = repository.reader();
        let workspace = ask(&mut reader, json!({ "ask": "workspace" }));
        let diff = read(&mut reader, &row(&workspace, "commit"));
        assert_eq!(diff["title"], "Change two");
        assert_eq!(diff["message"]["paragraphs"], json!(["It was wrong."]));
        assert_eq!(
            diff["message"]["trailers"],
            json!(["Co-Authored-By: Someone <a@b.c>"])
        );
        let lines = &diff["files"][0]["hunks"][0]["lines"];
        assert_eq!(
            lines[1]["parts"],
            json!([["const two = ", "", false], ["2", "", true]])
        );
        let colors = ask(
            &mut reader,
            json!({ "ask": "colors", "load": diff["load"], "file": 0 }),
        );
        let parts = colors[0]["lines"][2]["parts"].as_array().unwrap();
        assert_eq!(parts[0], json!(["const", "k", false]));
        assert_eq!(parts.last().unwrap(), &json!(["3", "n", true]));
    }

    #[test]
    fn a_favorite_is_there_the_next_time() {
        let repository = Repository::new("favorite");
        let state = Repository::new("favorite-state");
        let mut reader = Reader::new(Some(state.0.clone()));
        reader.open(&repository.0).unwrap();
        let path = ask(&mut reader, json!({ "ask": "start" }))["repository"]["path"].clone();
        ask(
            &mut reader,
            json!({ "ask": "favorite", "path": path, "favorite": true }),
        );
        let mut next = Reader::new(Some(state.0.clone()));
        next.open_latest();
        let start = ask(&mut next, json!({ "ask": "start" }));
        assert_eq!(start["repository"]["favorite"], true);
        assert_eq!(start["projects"][0]["path"], path);
        let start = ask(&mut next, json!({ "ask": "forget", "path": path }));
        assert_eq!(start["projects"], json!([]));
        assert_eq!(start["repository"]["path"], path);
    }

    #[test]
    fn follows_a_commit_that_was_amended() {
        let repository = Repository::new("amend");
        let mut reader = repository.reader();
        let workspace = ask(&mut reader, json!({ "ask": "workspace" }));
        let before = row(&workspace, "commit");
        read(&mut reader, &before);
        assert_eq!(ask(&mut reader, json!({ "ask": "changed" })), false);
        repository.save("a.ts", "const one = 1\nconst two = 4\n");
        assert_eq!(ask(&mut reader, json!({ "ask": "changed" })), true);
        repository.git(&["commit", "-q", "-a", "--amend", "--no-edit"]);
        let workspace = ask(&mut reader, json!({ "ask": "workspace" }));
        assert_ne!(workspace["selected"], before);
        assert_eq!(workspace["selected"], row(&workspace, "commit"));
    }

    #[test]
    fn sees_a_file_that_is_saved_twice() {
        let repository = Repository::new("saved");
        let mut reader = repository.reader();
        repository.save("a.ts", "const one = 10\n");
        ask(&mut reader, json!({ "ask": "workspace" }));
        assert_eq!(ask(&mut reader, json!({ "ask": "changed" })), false);
        repository.save("a.ts", "const one = 1000\n");
        assert_eq!(ask(&mut reader, json!({ "ask": "changed" })), true);
    }

    #[test]
    fn marks_belong_to_the_diff_they_were_made_on() {
        let repository = Repository::new("viewed");
        let mut reader = repository.reader();
        let workspace = ask(&mut reader, json!({ "ask": "workspace" }));
        let key = row(&workspace, "commit");
        let old = read(&mut reader, &key)["load"].clone();
        let load = read(&mut reader, &key)["load"].clone();
        let mark = |load: &Value| {
            serde_json::from_value(
                json!({ "ask": "viewed", "load": load, "file": 0, "viewed": true }),
            )
            .unwrap()
        };
        assert!(reader.answer(mark(&old)).is_err());
        assert!(reader.answer(mark(&load)).is_ok());
        assert_eq!(read(&mut reader, &key)["files"][0]["viewed"], true);
    }

    #[test]
    fn counts_the_lines_left_out_between_hunks() {
        let patch = "diff --git a/a b/a\n--- a/a\n+++ b/a\n\
            @@ -5,2 +5,3 @@ one\n a\n+b\n c\n@@ -20 +21 @@ two\n-d\n+e\n";
        let file = diff::parse(patch).remove(0);
        let gaps: Vec<u32> = hunks(&file, &FileColors::default())
            .iter()
            .map(|h| h.gap)
            .collect();
        assert_eq!(gaps, [4, 13]);
    }

    /// Each line as its kind, its numbers and its text.
    fn shown(changes: &str) -> Vec<String> {
        let patch = format!("diff --git a/a b/a\n--- a/a\n+++ b/a\n{changes}");
        let file = diff::parse(&patch).remove(0);
        let hunks = hunks(&file, &FileColors::default());
        let lines = hunks[0].lines.iter().map(|line| {
            let text: String = line.parts.iter().map(|part| part.0).collect();
            let number = |n: Option<u32>| n.map_or("-".into(), |n| n.to_string());
            let (old, new) = (number(line.old), number(line.new));
            format!("{} {old} {new} {text}", line.kind)
        });
        lines.collect()
    }

    #[test]
    fn shows_a_line_that_was_only_indented_once() {
        assert_eq!(
            shown(
                "@@ -1,3 +1,5 @@\n-one();\n-two(1);\n+group(() => {\n+  one();\n+  two(2);\n+});\n end\n"
            ),
            [
                "add - 1 group(() => {",
                "indent 1 2   one();",
                "del 2 - two(1);",
                "add - 3   two(2);",
                "add - 4 });",
                "same 3 5 end",
            ]
        );
    }

    #[test]
    fn marks_the_indentation_and_keeps_the_one_before() {
        let patch = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-  one();\n+    one();\n";
        let file = diff::parse(patch).remove(0);
        let view = json!(hunks(&file, &FileColors::default()));
        let line = &view[0]["lines"][0];
        assert_eq!(line["was"], "  ");
        assert_eq!(
            line["parts"],
            json!([["    ", "", true], ["one();", "", false]])
        );
        assert_eq!(view[0]["pairs"], json!([[0, 0]]));
    }

    #[test]
    fn other_changes_are_not_taken_for_indentation() {
        // A lone bracket, a missing end of line, and spaces inside a line.
        for changes in [
            "@@ -1,2 +1,2 @@\n-one\n-}\n+two\n+  }\n",
            "@@ -1 +1 @@\n-one\n\\ No newline at end of file\n+one\n",
            "@@ -1 +1 @@\n-a b\n+  a  b\n",
        ] {
            let lines = shown(changes);
            assert!(!lines.iter().any(|l| l.starts_with("indent")), "{lines:?}");
        }
    }

    #[test]
    fn joins_wrapped_lines_but_keeps_lists() {
        let message = read_message(
            "\nOne sentence\nover two lines.\n\n- first\n  goes on\n- second\n\n    code\n    more\n",
        );
        assert_eq!(
            message.paragraphs,
            [
                "One sentence over two lines.",
                "- first goes on\n- second",
                "    code\n    more"
            ]
        );
        assert_eq!(message.trailers, Vec::<String>::new());
    }
}
