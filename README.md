# Unclutter

Unclutter assists with maintenance of folders that tend to accumulate junk by marking older files for deletion review.

**Current version** `0.1.0-alpha.2` (Linux testing preview). Run `unclutter --version` to check your installed build.

## Install on Linux

Before installing, make sure you have Git, Rust and Cargo (1.92 or later), a C compiler, pkg-config, and the development packages for GTK 4 (4.10 or later), Libadwaita (1.4 or later), GLib/GIO (2.70 or later), and SQLite (3.35 or later). Paste these commands into a terminal.

```sh
git clone https://github.com/Divie511/Unclutter &&
  cd Unclutter &&
  cargo install --path apps/linux --locked
```

Launch with `unclutter` or run `~/.cargo/bin/unclutter` directly. To run from the checkout, use `cargo run --locked -p unclutter`.

## Usage

Downloads, Screenshots, `/tmp`, and `/var/tmp` start unchecked. On Linux, Screenshots points to the Screenshots subfolder of your Pictures directory. Use the **Add Folder** icon for other locations. The queue combines files from the checked folders. Use **Select All** at the top of the folder list to check or uncheck every folder. Right-click a folder and choose **Remove from List** to remove it from Unclutter. Drag the divider to resize the sidebar.

Use **File type** in **Review** to narrow the queue. Select files with the row checkboxes, **Select All**, or the usual desktop selection shortcuts. **Keep for Now** hides the selection for the configured number of days. **Keep Permanently** hides it until you select it in **Kept Files** and choose **Remove from Kept**. Select **Move to Trash** to review the selected file count and confirm moving those files to Linux system Trash. Files that cannot be moved are reported in the queue. **Kept Files** can be filtered by file type, permanent or temporary keeps, and the sidebar folders. All folders start selected each time you open **Kept Files**. It shows time remaining and expiry for temporary keeps, sorted by earliest expiry, with permanent keeps last. Both timing settings default to 30 days. Select **Refresh** to apply and save changes to timing.

When multiple folders are checked, Review shows the source folder below each filename. The **Subfolders** section lists the direct, visible subfolders of checked locations. Use **Add to Review** to save and check a subfolder in the sidebar. Each checked location is scanned one level deep.

The app uses creation time as an estimate of arrival. When creation time is unavailable, it measures age from the first time Unclutter sees a file it can identify. It stores folder choices, check states, and keep decisions in `$XDG_STATE_HOME/unclutter/state.sqlite3`, which defaults to `~/.local/state/unclutter/state.sqlite3`.

If a Trash operation is interrupted, reopening Unclutter reports how many files it never attempted and how many have an unknown outcome. The review queue is rebuilt from the checked folders, and any further move requires a new confirmation.

Run the workspace tests with `cargo test --workspace --locked`.
Run the Linux Trash integration test with `bash scripts/test-linux-trash.sh`. It uses GIO, GVfs, D-Bus, and disposable files on both the checkout’s filesystem and a writable mount without Trash support. It uses `/dev/shm` for the second mount by default. Set `UNCLUTTER_NO_TRASH_BASE` to use a different one.

## Windows developer preview

Build the WinUI review queue on Windows 11 x64 with the [Windows developer instructions](apps/windows/README.md).

## Contributions

Code written with assistance from OpenAI Codex.
