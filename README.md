# Unclutter

Unclutter helps you review older files in Downloads, Screenshots, and folders you choose. Keep files temporarily or permanently, or move them to system Trash after confirming your selection.

## 1. Clone the repository

Open a terminal on Linux and run the following commands. If `git` is missing, install it with your distribution’s package manager first.

```sh
git clone https://github.com/Divie511/Unclutter
cd Unclutter
```

Run the remaining build and installation commands from the `Unclutter` directory.

## 2. Install the prerequisites

Install Rust and Cargo with a recent stable toolchain. This checkout needs Rust 1.92 or later. If your distribution ships an older toolchain, use the official Rust installer, then open a new terminal. [Install Rust](https://rust-lang.org/tools/install/)

```sh
rustc --version
cargo --version
```

Install a C compiler, `pkg-config`, and the development libraries for GTK 4 (4.10+), Libadwaita (1.4+), GLib/GIO (2.70+), and SQLite (3.35+). Use the command for your distribution.

**Ubuntu 24.04 or later**

```sh
sudo apt update
sudo apt install build-essential pkg-config libgtk-4-dev libadwaita-1-dev libglib2.0-dev libsqlite3-dev
```

**Fedora**

```sh
sudo dnf install gcc pkgconf-pkg-config gtk4-devel libadwaita-devel glib2-devel sqlite-devel
```

**Arch Linux**

```sh
sudo pacman -Syu --needed base-devel gtk4 libadwaita glib2-devel sqlite
```

Check that the build can find the libraries.

```sh
pkg-config --modversion gtk4 libadwaita-1 gio-2.0 sqlite3
```

## 3. Install and launch Unclutter

Build and install the Linux app for your user account.

```sh
cargo install --path apps/linux --locked
unclutter
```

Cargo installs the executable in `~/.cargo/bin` by default. If your shell reports `unclutter: command not found`, launch it directly with `"${CARGO_HOME:-$HOME/.cargo}/bin/unclutter"` or add that directory to your `PATH`. Launch the app from a terminal in your graphical desktop session. [Cargo install](https://doc.rust-lang.org/cargo/commands/cargo-install.html)

To try the app directly from the checkout before installing it, run `cargo run --locked -p unclutter`.

## 4. Review your files

1. **Choose folders.** Downloads and Screenshots start unchecked. On Linux, the suggested Screenshots location is the Screenshots subfolder of your Pictures directory. Check the folders you want to scan, or use the **Add Folder** icon in the **Unclutter** sidebar for another location. The **Review** pane combines files from all checked folders.
2. **Set the timing.** **Older than (days)** controls when a file enters the queue. **Keep for (days)** controls how long a temporary keep lasts. Both default to 30. Select **Refresh** to apply and save changes. Changing the keep duration applies to new keep decisions.
3. **Select the files to act on.** Use individual checkboxes or **Select All** above the file list. The separate **Select All** in the sidebar checks or unchecks the saved folders.
4. **Choose an action.**
   - **Keep for Now** hides the selected files for the configured duration. Eligible files return to the queue after their keep expires.
   - **Keep Permanently** hides the selected files until you remove their keep decision.
   - **Move to Trash** shows the number of selected files and asks you to confirm. Files that are moved can be restored through your desktop’s Trash while they remain there. The app reports any files it couldn’t move.
5. **Manage saved choices.** Open **Kept Files** to see entries sorted by folder and duration, with permanent keeps last within each folder. Select entries and choose **Remove from Kept** to return them to normal review. To stop reviewing a folder, uncheck it or right-click it and choose **Remove from List**. Removing a folder from the list leaves its files on disk.

Unclutter checks direct children of each selected folder. It uses creation time to estimate file age, or the first time it observed an identifiable file when creation time is unavailable. Folder choices, timing settings, and keep decisions are saved locally in `$XDG_STATE_HOME/unclutter/state.sqlite3`, which defaults to `~/.local/state/unclutter/state.sqlite3`.

## Update or uninstall

To install the latest checked-out version from the repository, run:

```sh
git pull --ff-only
cargo install --path apps/linux --locked --force
```

To remove the installed executable, run `cargo uninstall unclutter`. The local database remains available if you reinstall.

## Run the tests

```sh
cargo test --workspace --locked
```
