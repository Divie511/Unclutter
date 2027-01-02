#[cfg(any(windows, test))]
mod identity;
#[cfg(windows)]
mod known;
#[cfg(windows)]
mod scan;

#[cfg(windows)]
pub use known::{KnownFolder, known_folder};
#[cfg(windows)]
pub use scan::{FolderScan, scan_folder};
