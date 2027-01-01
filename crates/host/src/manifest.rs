//! The output manifest: the files the last build wrote to the output
//! directory, kept in `.lsdocs-cache/outputs.json`, so the first build of
//! a later session deletes what that build wrote and this one does not
//! (an old hashed theme asset, a page whose source is gone). Within a
//! session, the host knows this from the build before.
//!
//! One output directory can hold several builds, one per format and output
//! prefix (`2.1/`, `2.0/`): the manifest keeps the last build of each, so
//! that building one never deletes another's files, nor a file another
//! build also wrote (a shared `versions.json`, say).
//!
//! The manifest only decides what to delete: files are still compared
//! with what is on disk before being skipped. It is kept with or without
//! the build cache.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The manifest's file name in the cache directory.
const FILE: &str = "outputs.json";

/// Bumped when the manifest's layout changes; others are ignored.
const FORMAT: u32 = 3;

#[derive(Debug, Default, Serialize, Deserialize)]
struct Manifest {
    format: u32,
    /// The last build of each output directory, prefix and format.
    builds: Vec<Build>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Build {
    /// The output directory, absolute.
    output_dir: PathBuf,
    /// The whole output prefix, `""` without one.
    prefix: String,
    /// The name of its format.
    format: String,
    /// The files written, relative to the output directory with `/`
    /// separators, sorted.
    files: Vec<String>,
}

/// What earlier builds wrote to an output directory.
#[derive(Debug, Default)]
pub(crate) struct Earlier {
    /// The files the last build of this format with this prefix wrote.
    pub files: Vec<String>,
    /// The files the last builds with other prefixes wrote, and those of
    /// other formats: never deleted.
    pub others: HashSet<String>,
}

/// The manifest's path for the project at `root`.
fn path(root: &Path) -> PathBuf {
    crate::cache::dir(root).join(FILE)
}

fn absolute(dir: &Path) -> PathBuf {
    std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf())
}

fn load(root: &Path) -> Manifest {
    let Ok(bytes) = std::fs::read(path(root)) else {
        return Manifest::default();
    };
    match serde_json::from_slice::<Manifest>(&bytes) {
        Ok(m) if m.format == FORMAT => m,
        Ok(_) => Manifest::default(),
        Err(e) => {
            tracing::debug!("ignoring the output manifest: {e}");
            Manifest::default()
        }
    }
}

/// What the last builds wrote to `output_dir`: of `format` with the output
/// `prefix` (`""` for none), and others. A session builds the formats
/// `session` together, so what they wrote with `prefix` is not of others.
/// Paths that would leave the output directory are dropped.
pub(crate) fn read(
    root: &Path,
    output_dir: &Path,
    prefix: &str,
    format: &str,
    session: &[&str],
) -> Earlier {
    let output_dir = absolute(output_dir);
    let mut earlier = Earlier::default();
    for build in load(root).builds {
        if build.output_dir != output_dir {
            continue;
        }
        let files = build
            .files
            .into_iter()
            .filter(|f| crate::is_safe_output_path(f));
        if build.prefix == prefix && build.format == format {
            earlier.files.extend(files);
        } else if build.prefix != prefix || !session.contains(&build.format.as_str()) {
            earlier.others.extend(files);
        }
    }
    earlier
}

/// Records `files` as what the last build of `format` with the output
/// `prefix` wrote to `output_dir`, keeping the other builds. A failure is logged, not
/// returned: without the manifest, a later session only prunes less.
pub(crate) fn write<'a>(
    root: &Path,
    output_dir: &Path,
    prefix: &str,
    format: &str,
    files: impl Iterator<Item = &'a String>,
) {
    let mut files: Vec<String> = files.cloned().collect();
    files.sort();
    let output_dir = absolute(output_dir);
    let mut manifest = load(root);
    manifest.format = FORMAT;
    manifest
        .builds
        .retain(|b| !(b.output_dir == output_dir && b.prefix == prefix && b.format == format));
    manifest.builds.push(Build {
        output_dir,
        prefix: prefix.to_owned(),
        format: format.to_owned(),
        files,
    });
    let path = path(root);
    let result = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| e.to_string())
        .and_then(|mut bytes| {
            bytes.push(b'\n');
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, bytes).map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        tracing::warn!("cannot write the output manifest {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// A fresh directory. A counter keeps parallel tests apart: a clock
    /// that only resolves microseconds (macOS) gives two of them the same
    /// time.
    fn project() -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "lsdocs-manifest-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// [`super::read`] in a session of HTML.
    fn read(root: &Path, output_dir: &Path, prefix: &str) -> Earlier {
        super::read(root, output_dir, prefix, "html", &["html"])
    }

    /// [`super::write`] for HTML.
    fn write<'a>(
        root: &Path,
        output_dir: &Path,
        prefix: &str,
        files: impl Iterator<Item = &'a String>,
    ) {
        super::write(root, output_dir, prefix, "html", files);
    }

    #[test]
    fn keeps_one_build_per_format() {
        let root = project();
        let out = root.join("_site");
        let html = ["a.html".to_owned(), "logo.svg".to_owned()];
        let pdf = ["a.pdf".to_owned(), "logo.svg".to_owned()];
        write(&root, &out, "", html.iter());
        super::write(&root, &out, "", "pdf", pdf.iter());
        let earlier = read(&root, &out, "");
        assert_eq!(earlier.files, html);
        assert_eq!(earlier.others, HashSet::from(pdf.clone()));
        // Built together, neither keeps what both have dropped.
        let earlier = super::read(&root, &out, "", "pdf", &["html", "pdf"]);
        assert_eq!(earlier.files, pdf);
        assert!(earlier.others.is_empty(), "{:?}", earlier.others);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn round_trips_for_the_same_output_dir_only() {
        let root = project();
        let out = root.join("_site");
        let files = ["b.html".to_owned(), "a.css".to_owned()];
        write(&root, &out, "", files.iter());
        assert_eq!(read(&root, &out, "").files, ["a.css", "b.html"]);
        assert!(read(&root, &root.join("other"), "").files.is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn drops_paths_outside_the_output_dir_and_bad_manifests() {
        let root = project();
        let out = root.join("_site");
        assert!(read(&root, &out, "").files.is_empty());
        let manifest = Manifest {
            format: FORMAT,
            builds: vec![Build {
                output_dir: absolute(&out),
                prefix: String::new(),
                format: "html".into(),
                files: vec!["../x".into(), "ok.html".into(), "/abs".into()],
            }],
        };
        std::fs::create_dir_all(crate::cache::dir(&root)).unwrap();
        std::fs::write(path(&root), serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert_eq!(read(&root, &out, "").files, ["ok.html"]);
        std::fs::write(path(&root), b"not json").unwrap();
        assert!(read(&root, &out, "").files.is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn keeps_one_build_per_prefix() {
        let root = project();
        let out = root.join("_site");
        let v21 = ["2.1/a.html".to_owned(), "versions.json".to_owned()];
        let v20 = ["2.0/a.html".to_owned(), "versions.json".to_owned()];
        write(&root, &out, "2.1", v21.iter());
        write(&root, &out, "2.0", v20.iter());
        write(&root, &out, "2.1", v21[..1].iter());
        let earlier = read(&root, &out, "2.1");
        assert_eq!(earlier.files, ["2.1/a.html"]);
        assert!(earlier.others.contains("2.0/a.html"));
        assert!(earlier.others.contains("versions.json"));
        assert_eq!(read(&root, &out, "2.0").files, v20);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
