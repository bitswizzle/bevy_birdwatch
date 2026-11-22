//! The `birdwatch` command line run through its own entry point, as an agent's shell
//! would run it, for the command-line tests of Meadow and Sunlit. Sunlit's tests include
//! this file by path, since a test helper cannot be a dependency.

use std::{
    ops::Deref,
    path::{Path, PathBuf},
};

use birdwatch_cli::run;

/// Runs `birdwatch` with `args` against sessions in `sessions`, returning the exit code
/// and what it printed, its errors after its results.
pub fn birdwatch(sessions: &Path, args: &[&str]) -> (u8, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let argv = ["birdwatch", "--sessions", sessions.to_str().unwrap()].into_iter().chain(args.iter().copied()).map(String::from);
    let code = run(argv, &mut out, &mut err);
    out.extend(err);
    (code, String::from_utf8(out).unwrap())
}

/// A sessions folder of this test's own. Dropping it stops any game it still serves and
/// removes it, so a test that failed midway leaves no game running.
pub struct Sessions(PathBuf);

impl Deref for Sessions {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Sessions {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Sessions {
    fn drop(&mut self) {
        if self.join("default").join("session.json").exists() { birdwatch(self, &["stop"]); }
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// A fresh sessions folder for the test `name`.
pub fn sessions(name: &str) -> Sessions {
    let dir = std::env::temp_dir().join(format!("birdwatch-cli-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    Sessions(dir)
}
