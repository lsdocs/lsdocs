//! Where a session's plugins keep their stashes.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::cache;

/// The directory holding each plugin's stash, absolute.
#[derive(Debug)]
pub(crate) enum StashRoot {
    /// Under the build cache, kept for later builds.
    Kept(PathBuf),
    /// Empty at first and this session's only: a plugin finds nothing of
    /// an earlier build in it, and the kept stashes, which cached results
    /// name files in, stay as they are. Deleted when dropped (a killed run leaves it to the
    /// system).
    Own(PathBuf),
}

impl StashRoot {
    /// The one under the build cache of the project at `root`.
    pub fn kept(root: &Path) -> Self {
        let dir = cache::dir(root).join("stash");
        Self::Kept(std::path::absolute(&dir).unwrap_or(dir))
    }

    /// A new, empty one in the system's temporary directory.
    pub fn own() -> io::Result<Self> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        loop {
            let dir = std::path::absolute(std::env::temp_dir())?.join(format!(
                "lsdocs-stash-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&dir) {
                Ok(()) => return Ok(Self::Own(dir)),
                // Left by a process that was killed.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }

    pub fn path(&self) -> &Path {
        let (Self::Kept(dir) | Self::Own(dir)) = self;
        dir
    }
}

impl Drop for StashRoot {
    fn drop(&mut self) {
        if let Self::Own(dir) = self {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
