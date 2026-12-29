# butview desktop

Read the diffs of a [GitButler](https://gitbutler.com) workspace in a window. The desktop version of [butview](https://github.com/hellerbenjamin/butview), with the same keys and the same viewed marks.

It is read only. It never stages, commits, moves or discards anything.

## Install

You need a recent stable [Rust](https://rustup.rs), git, and the web view of your system. The `but` command is only needed for GitButler workspaces.

```bash
# Debian, Ubuntu and Pop!_OS. Others: https://tauri.app/start/prerequisites
sudo apt install libwebkit2gtk-4.1-dev
cargo install --git https://github.com/hellerbenjamin/butview-desktop

butview-desktop --install  # adds it to your applications, and `bv` as a short command
```

## Use

```bash
bv             # the repository you are in, or the one opened last
bv ~/dev/app
```

`o` switches between projects: your favorites, then everything opened before. The star beside the name makes a project a favorite. `?` shows every key.

The name of a branch shows its whole diff, with its changed files listed below it. Switch to Commits at the top, or press `c`, to read its commits one by one. An amber ring means there is uncommitted work inside.

Pull request numbers come from GitButler, or in any other repository on GitHub from the [`gh`](https://cli.github.com) command when you are signed in to it: green for open, purple for merged, red for closed.

It reads the repository again when a file is saved or a branch moves. Commit messages are shown as text above their diff. A line that was only indented is shown once, with an arrow, instead of as removed and added. Viewed marks and the list of projects are kept in `~/.local/state/butview`, outside your repository.

## Code

- `ui` is the interface: plain HTML, CSS and JavaScript, with no build step.
- `src/reader.rs` answers what it asks. `cargo run --example ask -- <repository>` does the same over standard input, to try the interface in a browser.
- Reading git, GitButler and diffs is in `butview-core`, in the [butview](https://github.com/hellerbenjamin/butview) repository. `cargo update butview-core` takes its latest version. To try a change to it before it is pushed, with both repositories side by side:

```bash
cargo run --config 'patch."https://github.com/hellerbenjamin/butview".butview-core.path="../butview/core"'
```

butview is not affiliated with GitButler.

## License

MIT. Includes the fonts Inter and JetBrains Mono, under the SIL Open Font License.
