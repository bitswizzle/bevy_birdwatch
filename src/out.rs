//! Where a driver writes its shots, recordings, and report.

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

/// Default folders drivers in this process already took, so two drivers of one test do
/// not overwrite each other's files. A folder stays taken after its driver drops, since
/// a later driver in the same test would otherwise overwrite its report.
static CLAIMED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// `target/birdwatch/<name>`, named after the running test. libtest names each test's
/// thread after the test's path, and anything else writes to `run`.
pub(crate) fn default_folder() -> PathBuf {
    let thread = std::thread::current();
    let name = thread.name().filter(|name| *name != "main").map_or_else(|| "run".to_string(), |name| name.replace("::", "-"));
    claim(target_dir().join("birdwatch").join(name))
}

/// `folder`, or `folder-2`, `folder-3` and so on when another driver in this process
/// already writes to it.
fn claim(folder: PathBuf) -> PathBuf {
    let mut claimed = CLAIMED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut candidate = folder.clone();
    let mut n = 1;
    while claimed.contains(&candidate) {
        n += 1;
        candidate = folder.with_file_name(format!("{}-{n}", folder.file_name().unwrap_or_default().to_string_lossy()));
    }
    claimed.push(candidate.clone());
    candidate
}

/// Cargo's target directory: `CARGO_TARGET_DIR` when set, else the nearest ancestor of
/// the running binary that holds the `CACHEDIR.TAG` file Cargo writes into it, else
/// `target` in the working directory.
fn target_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CARGO_TARGET_DIR") { return dir.into(); }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.ancestors().find(|dir| dir.join("CACHEDIR.TAG").is_file()).map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("target"))
}
