# Unclutter

Unclutter reviews older files in a folder you choose. This Linux preview has a native review queue and saves which files you want to keep.

## Run on Linux

Install Rust with Cargo, pkg-config, and the development packages for GTK 4 (4.10 or later), Libadwaita, GLib/GIO (2.70 or later), and SQLite (3.35 or later). From the repository root, run:

```sh
cargo run --locked -p unclutter
```

The folder list starts with Downloads and Screenshots unchecked. On Linux, Screenshots points to the Screenshots subfolder of your Pictures directory. Use **Add Folder…** for other locations. The queue combines files from the checked folders. Use **Select All** at the top of the folder list to check or uncheck every folder. Use the minus button to remove a folder you added from the list. Drag the divider to resize the sidebar.

Select files with the row checkboxes, **Select All**, or the usual desktop selection shortcuts. **Keep for Now** hides the selection for the configured number of days. **Keep Permanently** hides it until you select it in **Kept Files** and choose **Remove from Kept**. Select **Move to Trash** to review the selected file count and confirm moving those files to Linux system Trash. Files that cannot be moved are reported in the queue. Both timing settings default to 30 days. Select **Refresh** to apply and save changes to timing.

The app scans direct children and uses creation time as an estimate of arrival. When creation time is unavailable, it measures age from the first time Unclutter sees a file it can identify. It stores folder choices, check states, and keep decisions in `$XDG_STATE_HOME/unclutter/state.sqlite3`, which defaults to `~/.local/state/unclutter/state.sqlite3`.

Run the workspace tests with `cargo test --workspace --locked`.
