//! The build cache: plugin results on disk, keyed by a hash of everything
//! they depend on, so unchanged work is not done again. Cached are parse,
//! hook and render results. A document hook's result is keyed on the
//! document plus a digest of each export the hook reads and of each
//! earlier project hook result of its own plugin (which the plugin may
//! keep and use, as a legacy transformer's generated documents); so an
//! edit that changes no exported data, such as rewording a paragraph,
//! leaves the other pages' results valid. A project hook's result is
//! keyed on the exports it reads; one that reads `any` is not cached, as
//! no key covers what it reads.
//!
//! Only plugins that declare a cache key in their capabilities
//! (`Capabilities::cache`) are cached. A result's key covers the cache
//! format, the lsdocs version, the plugin's name, its name in the config
//! (results may depend on it), version, settings files and
//! cache key, the project and `[site]` settings (but not the file list), the
//! phase, and the request's input. Entries are MessagePack files named by
//! their key in `.lsdocs-cache/` at the project root. `used.json` there
//! lists, for each format, the keys its last build used. A build replaces
//! the lists of its own formats, and entries on no list are deleted, so the
//! cache holds what the last build of each format needed. Other files in
//! the directory (the output manifest) are left alone.
//!
//! The formats of one build share the cache: when two ask for a result at
//! the same time, one makes it and the other waits ([`get_or_make`]). A
//! build of several formats that is not to use the cache has one in memory
//! for this alone.
//!
//! A result may list files it depends on (`dependencies`, such as included
//! files); its entry records a digest of each (or that it was missing), and
//! is only reused while they are unchanged. A directory among them is
//! unchanged while no name in it comes or goes.
//!
//! Cached results replay the diagnostics they carry; logs, progress and
//! diagnostics a plugin sent as notifications are not replayed.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use lsdocs_protocol::doctree::Document;
use lsdocs_protocol::{
    HookDocumentResult, HookProjectResult, InitializeParams, PROTOCOL_VERSION, ProjectInfo,
    RenderResult, msgpack,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

use lsdocs_runtime::PluginClient;

use crate::HostError;

/// Bumped when the layout of cache entries or what keys cover changes.
const FORMAT: &str = "lsdocs-cache-3";

/// Where the cache lives, relative to the project root.
pub const DIR: &str = ".lsdocs-cache";

/// The file that lists the keys each format uses.
const USED: &str = "used.json";

/// The keys used, by the name of the format they were used for.
type Used = BTreeMap<String, BTreeSet<String>>;

/// The build cache. Entries are kept in memory as well as on disk, so a
/// session's later builds do not read them back from disk.
pub(crate) struct Cache {
    /// None for one in memory only.
    dir: Option<PathBuf>,
    /// The project directory, which relative dependency paths start from.
    root: PathBuf,
    /// The project and `[site]` settings part of every key.
    settings: Vec<u8>,
    /// Encoded entries, by key.
    memory: Mutex<HashMap<String, Arc<Vec<u8>>>>,
    /// Keys read or written by the current build; those used before the
    /// formats part (parses) under `""`.
    used: Mutex<Used>,
    /// Keys whose results the current build made.
    made: Mutex<HashSet<String>>,
    /// The results being made.
    making: Mutex<HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>>,
    /// Sources whose text is an overlay (editor text) in the current build.
    volatile_sources: Mutex<HashSet<String>>,
    /// Keys of results derived from overlay text: kept in memory only.
    volatile_keys: Mutex<HashSet<String>>,
    /// The key of each source's last one-document parse (memory only).
    remembered: Mutex<HashMap<String, String>>,
    hits: AtomicUsize,
}

impl Cache {
    /// The cache in `dir`, for a project with these settings.
    pub fn new(dir: PathBuf, init: &InitializeParams) -> Self {
        let project = ProjectInfo {
            files: Vec::new(),
            ..init.project.clone()
        };
        Self {
            dir: Some(dir),
            root: project.root.clone().map(PathBuf::from).unwrap_or_default(),
            settings: serde_json::to_vec(&(&project, &init.site)).unwrap_or_default(),
            memory: Mutex::default(),
            used: Mutex::default(),
            made: Mutex::default(),
            making: Mutex::default(),
            volatile_sources: Mutex::default(),
            volatile_keys: Mutex::default(),
            remembered: Mutex::default(),
            hits: AtomicUsize::new(0),
        }
    }

    /// A cache in memory, for one build of a project with these settings.
    pub fn in_memory(init: &InitializeParams) -> Self {
        Self {
            dir: None,
            ..Self::new(PathBuf::new(), init)
        }
    }

    /// The key for `plugin`'s result in `phase` for an input made of
    /// `parts`, or `None` if the plugin may not be cached.
    pub fn key(&self, plugin: &PluginClient, phase: &str, parts: &[&[u8]]) -> Option<String> {
        let plugin_key = plugin.capabilities().cache.as_deref()?;
        let mut hasher = blake3::Hasher::new();
        let unread = plugin.unread().join("\n");
        let fields: [&[u8]; 11] = [
            FORMAT.as_bytes(),
            env!("CARGO_PKG_VERSION").as_bytes(),
            // An entry lacks the fields a later version of the protocol
            // added.
            PROTOCOL_VERSION.as_bytes(),
            plugin.plugin_name().as_bytes(),
            // The instance: results may depend on its config name (a legacy
            // transformer names its export after it).
            plugin.name().as_bytes(),
            plugin.version().as_bytes(),
            plugin.config_digest(),
            plugin_key.as_bytes(),
            // It may have left out the entries nobody reads.
            unread.as_bytes(),
            &self.settings,
            phase.as_bytes(),
        ];
        for field in fields.iter().chain(parts) {
            // Length-prefixed, so field boundaries cannot be confused.
            hasher.update(&(field.len() as u64).to_le_bytes());
            hasher.update(field);
        }
        Some(hasher.finalize().to_hex().to_string())
    }

    fn path(&self, key: &str) -> Option<PathBuf> {
        Some(self.dir.as_ref()?.join(format!("{key}.msgpack")))
    }

    fn mark(&self, format: &str, key: &str) {
        self.used
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(format.to_owned())
            .or_default()
            .insert(key.to_owned());
    }

    /// Starts a build: resets which entries are used and the hit count.
    pub fn begin_build(&self) {
        self.used
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.volatile_keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.made
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.hits.store(0, Ordering::Relaxed);
    }

    /// The entry for `key`, if there is a readable one whose dependencies
    /// are unchanged, used for `format` (`""` for what is not for one).
    pub fn get<T: DeserializeOwned>(&self, format: &str, key: &str) -> Option<T> {
        let remembered = self
            .memory
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .cloned();
        let bytes = match remembered {
            Some(bytes) => bytes,
            None => {
                let bytes = Arc::new(std::fs::read(self.path(key)?).ok()?);
                self.memory
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(key.to_owned(), bytes.clone());
                bytes
            }
        };
        let entry: Entry<T> = msgpack::decode(&bytes).ok()?;
        let fresh = entry
            .files
            .iter()
            .all(|(path, digest)| file_digest(&self.root, path) == *digest);
        if !fresh {
            return None;
        }
        self.mark(format, key);
        let made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        if !made.contains(key) {
            self.hits.fetch_add(1, Ordering::Relaxed);
        }
        Some(entry.value)
    }

    /// The entry for `key`, or else what `run` makes, which is stored. If
    /// another task is making it, this waits for that one, and runs `run`
    /// only if that one fails.
    pub async fn get_or_make<T>(
        &self,
        format: &str,
        key: &str,
        run: impl Future<Output = Result<T, HostError>>,
    ) -> Result<T, HostError>
    where
        T: Serialize + DeserializeOwned + Dependencies,
    {
        // Held while `run` runs; let go of if this is dropped too.
        let turn = {
            let mut making = self.making.lock().unwrap_or_else(PoisonError::into_inner);
            match making.get(key).and_then(std::sync::Weak::upgrade) {
                Some(turn) => turn,
                None => {
                    let turn = Arc::default();
                    making.insert(key.to_owned(), Arc::downgrade(&turn));
                    turn
                }
            }
        };
        let held = turn.lock().await;
        let result = match self.get(format, key) {
            Some(value) => Ok(value),
            None => run.await.inspect(|value| {
                self.put(format, key, value, value.dependencies());
            }),
        };
        drop(held);
        let mut making = self.making.lock().unwrap_or_else(PoisonError::into_inner);
        if Arc::strong_count(&turn) == 1 {
            making.remove(key);
        }
        result
    }

    /// Stores `value` under `key`, with the state of the files it depends
    /// on. Failing to write only costs a cache miss next time, so errors
    /// are logged, not returned.
    pub fn put<T: Serialize>(&self, format: &str, key: &str, value: &T, dependencies: &[String]) {
        let persist = !self
            .volatile_keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(key);
        self.made
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned());
        self.store(format, key, value, dependencies, persist);
    }

    /// Stores `value`, a one-document parse of `source`, under `key` in
    /// memory only, as [`Cache::put`] does for results derived from overlay
    /// text. It replaces the source's last one: only the latest text is
    /// worth keeping while typing.
    pub fn remember<T: Serialize>(
        &self,
        source: &str,
        key: &str,
        value: &T,
        dependencies: &[String],
    ) {
        let last = self
            .remembered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(source.to_owned(), key.to_owned());
        if let Some(last) = last.filter(|last| last != key) {
            self.memory
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&last);
        }
        self.store("", key, value, dependencies, false);
    }

    /// Which sources are overlays in this build (see [`Cache::put`]).
    pub fn set_volatile(&self, sources: HashSet<String>) {
        *self
            .volatile_sources
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = sources;
    }

    /// Whether `source` is an overlay in this build; `None` asks whether
    /// any is (results of project hooks may derive from any document).
    pub fn is_volatile(&self, source: Option<&str>) -> bool {
        let sources = self
            .volatile_sources
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match source {
            Some(source) => sources.contains(source),
            None => !sources.is_empty(),
        }
    }

    /// Marks `key` as derived from overlay text: [`Cache::put`] keeps it in
    /// memory only.
    pub fn mark_volatile(&self, key: &str) {
        self.volatile_keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned());
    }

    fn store<T: Serialize>(
        &self,
        format: &str,
        key: &str,
        value: &T,
        dependencies: &[String],
        persist: bool,
    ) {
        self.mark(format, key);
        let entry = EntryRef {
            files: dependencies
                .iter()
                .map(|path| (path.clone(), file_digest(&self.root, path)))
                .collect(),
            value,
        };
        let Ok(bytes) = msgpack::encode(&entry) else {
            return;
        };
        let bytes = Arc::new(bytes);
        self.memory
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned(), bytes.clone());
        let (true, Some(dir), Some(path)) = (persist, &self.dir, self.path(key)) else {
            return;
        };
        let result = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(dir)?;
            // Write then rename, so a reader never sees a partial entry.
            let temp = dir.join(format!("{key}.tmp"));
            std::fs::write(&temp, &*bytes)?;
            std::fs::rename(&temp, path)
        })();
        if let Err(e) = result {
            tracing::debug!("could not write cache entry {key}: {e}");
        }
    }

    /// How many entries are in memory.
    #[cfg(test)]
    pub fn memory_len(&self) -> usize {
        self.memory
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// How many results came from the cache.
    pub fn hits(&self) -> usize {
        self.hits.load(Ordering::Relaxed)
    }

    /// Drops from memory the entries this build did not use (those on disk
    /// stay there).
    pub fn prune_memory(&self) {
        let used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
        self.memory
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|key, _| used.values().any(|keys| keys.contains(key)));
    }

    /// Deletes the entries that no format needs: from memory those that
    /// this build did not use, and from disk those that were not used by
    /// it or by the last build of another of the `known` formats, which
    /// the plugins can render. `built` names this build's formats, each
    /// with whether it was made: what one that failed would have used is
    /// not known, so what its last build used stays too.
    pub fn prune(&self, built: &[(&str, bool)], known: &BTreeSet<&str>) {
        self.prune_memory();
        let Some(dir) = &self.dir else {
            return;
        };
        let file = dir.join(USED);
        let before: Used = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let mut lists = before.clone();
        lists.retain(|format, _| known.contains(format.as_str()));
        {
            let used = self.used.lock().unwrap_or_else(PoisonError::into_inner);
            let none = BTreeSet::new();
            let of = |format: &str| used.get(format).unwrap_or(&none);
            for &(format, made) in built {
                let list = lists.entry(format.to_owned()).or_default();
                if made {
                    list.clear();
                }
                list.extend(of(format).iter().chain(of("")).cloned());
            }
        }
        if lists != before {
            let written = serde_json::to_vec(&lists)
                .map_err(std::io::Error::other)
                .and_then(|bytes| {
                    std::fs::create_dir_all(dir)?;
                    std::fs::write(&file, bytes)
                });
            if let Err(e) = written {
                tracing::debug!("could not write {}: {e}", file.display());
            }
        }
        let used: HashSet<&String> = lists.values().flatten().collect();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        // Only entries: other files here (the output manifest) are not the
        // cache's to delete.
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "msgpack") {
                continue;
            }
            let keep = path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|stem| used.contains(&stem.to_owned()));
            if !keep {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

/// The key for a request about `document`, plus `extra` input, if there is
/// a cache and `plugin` may be cached.
pub(crate) fn document_key(
    cache: &Option<Arc<Cache>>,
    plugin: &PluginClient,
    phase: &str,
    document: &Document,
    extra: &[u8],
) -> Option<String> {
    let cache = cache.as_ref()?;
    plugin.capabilities().cache.as_ref()?;
    let bytes = msgpack::encode(document).ok()?;
    let key = cache.key(plugin, phase, &[&bytes, extra])?;
    if cache.is_volatile(Some(&document.source)) {
        cache.mark_volatile(&key);
    }
    Some(key)
}

/// A result that may depend on files.
pub(crate) trait Dependencies {
    /// Their paths.
    fn dependencies(&self) -> &[String];
}

macro_rules! dependencies {
    ($($result:ty),*) => {
        $(impl Dependencies for $result {
            fn dependencies(&self) -> &[String] {
                &self.dependencies
            }
        })*
    };
}

dependencies!(HookDocumentResult, HookProjectResult, RenderResult);

/// [`Cache::get_or_make`] if there is a cache and a key, else what `run`
/// makes.
pub(crate) async fn get_or_make<T>(
    cache: &Option<Arc<Cache>>,
    format: &str,
    key: &Option<String>,
    run: impl Future<Output = Result<T, HostError>>,
) -> Result<T, HostError>
where
    T: Serialize + DeserializeOwned + Dependencies,
{
    match (cache, key) {
        (Some(cache), Some(key)) => cache.get_or_make(format, key, run).await,
        _ => run.await,
    }
}

/// A cache entry: the result, and the digest of each file it depends on
/// (`None` for a missing file).
#[derive(serde::Deserialize)]
struct Entry<T> {
    files: Vec<(String, Option<String>)>,
    value: T,
}

#[derive(Serialize)]
struct EntryRef<'a, T> {
    files: Vec<(String, Option<String>)>,
    value: &'a T,
}

/// A digest of the file at `path` (relative to `root`, or absolute), or
/// `None` if it cannot be read. A directory's is of the names in it, and
/// which are directories, but for hidden ones, which editors make.
fn file_digest(root: &Path, path: &str) -> Option<String> {
    let path = root.join(path);
    if path.is_dir() {
        let mut names: Vec<String> = std::fs::read_dir(&path)
            .ok()?
            .flatten()
            .map(|entry| {
                let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
                let name = entry.file_name().to_string_lossy().into_owned();
                if is_dir { name + "/" } else { name }
            })
            .filter(|name| !name.starts_with('.'))
            .collect();
        names.sort();
        // No name has two slashes.
        return Some(
            blake3::hash(names.join("//").as_bytes())
                .to_hex()
                .to_string(),
        );
    }
    let bytes = std::fs::read(path).ok()?;
    Some(blake3::hash(&bytes).to_hex().to_string())
}

/// A digest of `value`, for keys that depend on it.
pub(crate) fn digest(value: &impl Serialize) -> Vec<u8> {
    let bytes = msgpack::encode(value).unwrap_or_default();
    blake3::hash(&bytes).as_bytes().to_vec()
}

/// The cache directory of the project at `root`.
pub fn dir(root: &Path) -> PathBuf {
    root.join(DIR)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// A result that depends on a directory is reused until a name in it
    /// comes or goes, whatever is in the files.
    #[test]
    fn directory_is_its_list_of_names() {
        let root = std::env::temp_dir().join(format!("lsdocs-cache-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/inner")).unwrap();
        std::fs::write(root.join("src/a.py"), "a").unwrap();
        let cache = Cache::new(
            root.join(DIR),
            &InitializeParams {
                project: ProjectInfo {
                    root: Some(root.to_string_lossy().into_owned()),
                    ..ProjectInfo::default()
                },
                ..InitializeParams::default()
            },
        );
        cache.put("html", "key", &1, &["src".to_owned()]);
        let hit = || cache.get::<i32>("html", "key").is_some();
        assert!(hit());
        std::fs::write(root.join("src/a.py"), "other").unwrap();
        std::fs::write(root.join("src/inner/b.py"), "b").unwrap();
        std::fs::write(root.join("src/.a.py.swp"), "").unwrap();
        assert!(hit());
        std::fs::write(root.join("src/c.py"), "c").unwrap();
        assert!(!hit());
        std::fs::remove_file(root.join("src/c.py")).unwrap();
        assert!(hit());
        // A file in place of the directory.
        std::fs::remove_dir_all(root.join("src/inner")).unwrap();
        std::fs::write(root.join("src/inner"), "").unwrap();
        assert!(!hit());
        std::fs::remove_dir_all(root.join("src")).unwrap();
        assert!(!hit());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
