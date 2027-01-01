//! The builds of a session's formats: each one's run through the hooks,
//! render and the hooks after it, and writing what the runs made.
//!
//! Runs do not see each other. They go on at the same time and share the
//! cache, so that what is the same for two formats is made once; each
//! plugin's `max_concurrency` is for all of them. Their files are kept in
//! memory until every run has ended, and then written format by format in
//! the order the formats were given: which of two files with one path is
//! written does not depend on timing.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lsdocs_protocol::doctree::Document;
use lsdocs_protocol::{
    Data, Diagnostic, Entry, FILES, FileBase, FileContent, FileEntry, PAGES, RenderParams,
    RenderedPage, Severity,
};
use lsdocs_runtime::{FormatPlan, Plugins};

use crate::cache::{self, Cache};
use crate::{
    BuildReport, FormatReport, HostError, Phase, add_dependencies, add_diagnostics, clash, entries,
    in_parallel, manifest, normalize, outside_base, places, schedule, write_if_changed,
};

/// What every run of a build uses.
pub(crate) struct Shared<'a> {
    pub plugins: &'a Plugins,
    pub cache: &'a Option<Arc<Cache>>,
    /// The project's directory.
    pub root: &'a Path,
    /// The source files no parser takes.
    pub assets: &'a [String],
    /// Whether to render.
    pub output: bool,
}

/// A file to write.
struct Output {
    /// Relative to the format's directory, the output prefix included.
    path: String,
    bytes: Vec<u8>,
    /// Who made it, for clashes.
    writer: String,
}

/// What the run of a format made.
pub(crate) struct Made {
    /// What the run adds to the build's report.
    pub report: BuildReport,
    outputs: Vec<Output>,
    /// The source files copied to the output.
    assets: Vec<String>,
}

/// Runs the build of one format over `documents`, which are normalized.
pub(crate) async fn run(
    shared: &Shared<'_>,
    plan: &FormatPlan,
    mut documents: Vec<Document>,
) -> Result<Made, HostError> {
    let Shared {
        plugins: set,
        cache,
        root,
        ..
    } = *shared;
    let several = set.plans().len() > 1;
    let suffix = if several {
        format!(" for {}", plan.format.name)
    } else {
        String::new()
    };
    let mut report = BuildReport::default();

    // The hooks before render, as the build graph allows: each document
    // walks the document hooks on its own; project hooks and exports wait
    // only for what they depend on.
    let phase = Phase::start(
        "transform",
        format_args!(
            "{} document(s), {} hook(s){suffix}",
            documents.len(),
            plan.graph.order.len()
        ),
    );
    let exported =
        schedule::run_pre_render(set, plan, &mut documents, cache, &mut report, root).await?;
    drop(phase);

    // References no plugin resolved show their text, with a warning (on
    // cached results too: this runs on the documents as they are now).
    for document in &mut documents {
        let mut missing = normalize::pending_references(document);
        missing.extend(normalize::unhandled_syntax(document));
        add_diagnostics(&mut report, &document.source, &document.sources, missing);
    }

    // A build without output (`lsdocs lint`) stops here: before render.
    let (true, Some(index)) = (shared.output, plan.renderer) else {
        report.documents = documents.len();
        report.trees = documents;
        return Ok(Made {
            report,
            outputs: Vec::new(),
            assets: Vec::new(),
        });
    };

    // Where the build is written: every path below is final (relative to
    // the output directory), so under the whole output prefix unless a
    // `files` entry is `outside`.
    let prefix = set.output_prefix();
    let joined = prefix.joined();
    let under = |rel: &str| match &joined {
        Some(joined) => format!("{joined}/{rel}"),
        None => rel.to_owned(),
    };
    // A book's files are its renderer's alone.
    let book = !plan.format.pages;

    // Render, documents in parallel.
    let mut outputs: Vec<Output> = Vec::new();
    let phase = Phase::start(
        "render",
        format_args!("{} document(s){suffix}", documents.len()),
    );
    let collections = &plan.collections;
    // Metadata is only kept if a hook reads `pages`.
    let wants_pages = collections.is_read(PAGES);
    let mut pages = Vec::new();
    // What renders wrote, by collection, in document order.
    let mut rendered: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
    // Who takes each output path, for clashes.
    let mut owners: HashMap<String, String> = HashMap::new();
    let renderer = &set.clients()[index];
    let format = plan.format.info();
    // A render's cache key covers the format, the plugins that draw nodes
    // in it, and the collections the renderer reads.
    let mut extra = cache::digest(&format);
    let mut render_cache = cache.clone();
    if let Some(cache) = cache {
        for (kind, &drawer) in &plan.drawn {
            match cache.key(&set.clients()[drawer], "draw", &[kind.as_bytes()]) {
                Some(key) => extra.extend_from_slice(key.as_bytes()),
                // What it draws may not be reused, nor a page with it.
                None => render_cache = None,
            }
        }
    }
    for item in renderer
        .capabilities()
        .render
        .iter()
        .flat_map(|render| &render.reads)
    {
        if let Data::Collection(c) = item
            && let Some(digest) = exported.sent.get(&c.name)
        {
            extra.extend_from_slice(digest);
        }
    }
    let results = in_parallel(documents, {
        let renderer = Arc::clone(renderer);
        let format = format.clone();
        let cache = render_cache;
        let extra = Arc::new(extra);
        move |document: Document| {
            let renderer = Arc::clone(&renderer);
            let format = format.clone();
            let cache = cache.clone();
            let extra = Arc::clone(&extra);
            async move {
                let source = document.source.clone();
                let sources = document.sources.clone();
                let metadata = if wants_pages {
                    document.metadata.clone()
                } else {
                    Default::default()
                };
                let key = cache::document_key(&cache, &renderer, "render", &document, &extra);
                let name = format.name.clone();
                let result = cache::get_or_make(&cache, &name, &key, async {
                    tracing::trace!("render: {source}");
                    Ok(renderer.render(RenderParams { document, format }).await?)
                })
                .await?;
                Ok::<_, HostError>((source, sources, metadata, result))
            }
        }
    })
    .await;
    let label = format!("{}/render", renderer.name());
    for result in results {
        let (source, sources, metadata, mut result) = result?;
        add_diagnostics(&mut report, &source, &sources, result.diagnostics);
        add_dependencies(&mut report, root, &result.dependencies);
        let writer = entries::Writer {
            who: lsdocs_runtime::collections::HookOrRender::Render(index),
            label: &label,
            from: renderer.plugin_name(),
            stash: renderer.stash(),
            source: Some(&source),
        };
        let mut problems = Vec::new();
        let written = std::mem::take(&mut result.entries);
        for (name, entry) in entries::stamp(collections, &writer, written, &mut problems) {
            rendered.entry(name).or_default().push(entry);
        }
        report.diagnostics.extend(problems);
        if book {
            report.documents += 1;
            continue;
        }
        let stem = match source.rsplit_once('.') {
            Some((stem, _)) if !stem.is_empty() && !stem.ends_with('/') => stem,
            _ => &source,
        };
        if result.extension.is_empty() {
            report.diagnostics.push(Diagnostic {
                severity: Severity::Error,
                message: format!("{label} gave no `extension` for the page"),
                source: Some(source),
                ..Diagnostic::default()
            });
            continue;
        }
        let path = format!("{stem}.{}", result.extension);
        let writer = format!("{} (the page of `{source}`)", renderer.name());
        if let Some(earlier) = owners.get(&under(&path)) {
            report
                .diagnostics
                .push(clash(&under(&path), earlier, &writer));
            continue;
        }
        owners.insert(under(&path), writer.clone());
        outputs.push(Output {
            path: under(&path),
            bytes: result.output,
            writer,
        });
        if wants_pages {
            pages.push(RenderedPage {
                source,
                path,
                metadata,
            });
        }
        report.documents += 1;
    }
    drop(phase);

    // The index and audit hooks: given `pages`, `files` and the collections
    // renderers wrote, after the entries hooks wrote to them before render.
    let phase = Phase::start(
        "post-render",
        format_args!("{} page(s){suffix}", pages.len()),
    );
    let mut held = exported.held.clone();
    for (name, entries) in rendered {
        held.entry(name).or_default().extend(entries);
    }
    let mut files = held.remove(FILES).unwrap_or_default();
    if collections
        .collections
        .get(FILES)
        .is_some_and(|c| !c.readers.is_empty())
    {
        held.insert(FILES.into(), files.clone());
    }
    if wants_pages {
        let mut entries = Vec::with_capacity(pages.len());
        for page in &pages {
            let value = serde_json::to_value(page)
                .map_err(|e| HostError::Internal(format!("cannot encode the pages: {e}")))?;
            entries.push(Entry {
                from: "lsdocs".into(),
                source: Some(page.source.clone()),
                value,
            });
        }
        held.insert(PAGES.into(), entries);
    }
    let mut after =
        schedule::run_post_render(set, plan, held, &exported, cache, &mut report, root).await?;
    files.extend(after.remove(FILES).unwrap_or_default());
    drop(phase);

    // `files`: every entry, after the pages and copied files. A path taken
    // twice is an error.
    let assets: Vec<String> = if book {
        files.retain(|entry| entry.from == renderer.plugin_name());
        Vec::new()
    } else {
        shared.assets.to_vec()
    };
    for rel in &assets {
        let writer = copied(rel);
        if let Some(earlier) = owners.get(&under(rel)) {
            report
                .diagnostics
                .push(clash(&under(rel), earlier, &writer));
        }
        owners.insert(under(rel), writer);
    }
    for entry in files {
        let file: FileEntry = match serde_json::from_value(entry.value) {
            Ok(file) => file,
            Err(e) => {
                return Err(HostError::Internal(format!(
                    "a `files` entry from `{}` passed its shape check but is not a file: {e}",
                    entry.from
                )));
            }
        };
        let writer = format!("`{}`", entry.from);
        let path = match file.base {
            None => under(&file.path),
            Some(FileBase::Outside) => match outside_base(set, prefix, &entry.from) {
                Some(base) if base.is_empty() => file.path.clone(),
                Some(base) => format!("{base}/{}", file.path),
                None => {
                    report.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        message: format!(
                            "{writer} wrote `{}` outside its output prefix, but declares none",
                            file.path
                        ),
                        code: Some("outside-without-prefix".into()),
                        ..Diagnostic::default()
                    });
                    continue;
                }
            },
        };
        if let Some(earlier) = owners.get(&path) {
            report.diagnostics.push(clash(&path, earlier, &writer));
            continue;
        }
        let bytes = match file.content {
            FileContent::Bytes(bytes) => bytes,
            FileContent::Stash(path) => match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(e) => {
                    report.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        message: format!(
                            "cannot read `{path}`, which {writer} wrote for `{}`: {e}",
                            file.path
                        ),
                        code: Some("file-unreadable".into()),
                        ..Diagnostic::default()
                    });
                    continue;
                }
            },
        };
        owners.insert(path.clone(), writer.clone());
        outputs.push(Output {
            path,
            bytes,
            writer,
        });
    }
    Ok(Made {
        report,
        outputs,
        assets,
    })
}

fn copied(rel: &str) -> String {
    format!("the copied file `{rel}`")
}

/// Adds the diagnostics of the runs (each a format's name with what its
/// run reported) to `into`. What all report is added once; what only some
/// do names their formats.
pub(crate) fn merge_diagnostics(runs: Vec<(&str, Vec<Diagnostic>)>, into: &mut Vec<Diagnostic>) {
    let key = |d: &Diagnostic| {
        let mut d = d.clone();
        places::unmark(&mut d);
        serde_json::to_string(&d).unwrap_or_default()
    };
    let all = runs.len();
    let mut reported: HashMap<String, Vec<&str>> = HashMap::new();
    for (format, diagnostics) in &runs {
        for d in diagnostics {
            let formats = reported.entry(key(d)).or_default();
            if formats.last() != Some(format) {
                formats.push(format);
            }
        }
    }
    for mut d in runs.into_iter().flat_map(|(_, diagnostics)| diagnostics) {
        if let Some(formats) = reported.remove(&key(&d)) {
            if formats.len() < all {
                d.message.push_str(&format!(" ({})", formats.join(", ")));
            }
            into.push(d);
        }
    }
}

/// Where a format's files go, and what is there.
#[derive(Debug)]
pub(crate) struct Target {
    pub format: String,
    pub dir: PathBuf,
    /// Digests of the files the last build left there.
    written: HashMap<String, blake3::Hash>,
    /// From the output manifest: the files an earlier session's last build
    /// wrote, until a build of this session has pruned against them, and
    /// the files of builds with other output prefixes and formats, never
    /// deleted.
    earlier: manifest::Earlier,
}

impl Target {
    /// One for each of the session's formats, given the project's output
    /// directory.
    pub fn of(plugins: &Plugins, root: &Path, output_dir: &Path) -> Vec<Self> {
        let formats: Vec<&str> = plugins
            .plans()
            .iter()
            .map(|p| p.format.name.as_str())
            .collect();
        let prefix = plugins.output_prefix().joined().unwrap_or_default();
        plugins
            .plans()
            .iter()
            .map(|plan| {
                let format = &plan.format.name;
                let dir = if plan.format.separate {
                    beside(output_dir, format)
                } else {
                    output_dir.to_owned()
                };
                Self {
                    earlier: manifest::read(root, &dir, &prefix, format, &formats),
                    format: format.clone(),
                    dir,
                    written: HashMap::new(),
                }
            })
            .collect()
    }
}

/// `<dir>-<format>`.
fn beside(dir: &Path, format: &str) -> PathBuf {
    // Without a `/` or `.` at its end, which `components` drops.
    let mut path = dir.components().collect::<PathBuf>().into_os_string();
    path.push(format!("-{format}"));
    path.into()
}

/// Who wrote each path of each directory, and the file's digest.
type Owners = HashMap<(PathBuf, String), (String, blake3::Hash)>;

/// Writes what the runs made, one for each of `targets`, and deletes what
/// the last build wrote and this one did not. Adds to `report` what was
/// written and a [`FormatReport`] for each; a format that failed keeps the
/// files it had.
pub(crate) fn write(
    targets: &mut [Target],
    runs: Vec<Result<Made, HostError>>,
    source_dir: &Path,
    prefix: Option<&str>,
    report: &mut BuildReport,
) {
    let mut owners = Owners::new();
    let mut current: Vec<Option<HashMap<String, blake3::Hash>>> = Vec::new();
    for (target, run) in targets.iter().zip(runs) {
        let mut of = FormatReport {
            name: target.format.clone(),
            output_dir: target.dir.clone(),
            ..FormatReport::default()
        };
        let written = run.and_then(|made| {
            of.documents = made.report.documents;
            write_one(target, made, source_dir, prefix, &mut owners, report)
        });
        match written {
            Ok((files, assets)) => {
                of.written = files.len();
                of.assets = assets;
                current.push(Some(files));
            }
            Err(error) => {
                of.error = Some(error);
                current.push(None);
            }
        }
        report.formats.push(of);
    }

    // A path stays while any format that shares the directory has it.
    let kept: HashSet<(PathBuf, String)> = targets
        .iter()
        .zip(&current)
        .flat_map(|(target, files)| {
            let of = |rel: &String| (target.dir.clone(), rel.clone());
            match files {
                Some(files) => files.keys().map(of).collect::<Vec<_>>(),
                None => target
                    .written
                    .keys()
                    .chain(&target.earlier.files)
                    .map(of)
                    .collect(),
            }
        })
        .collect();
    for (i, (target, files)) in targets.iter_mut().zip(current).enumerate() {
        let Some(files) = files else {
            continue;
        };
        let mut stale: Vec<&String> = target
            .written
            .keys()
            .chain(&target.earlier.files)
            .filter(|rel| {
                !kept.contains(&(target.dir.clone(), (*rel).clone()))
                    && !target.earlier.others.contains(*rel)
            })
            .collect();
        stale.sort();
        stale.dedup();
        for rel in &stale {
            let path = target.dir.join(rel);
            match std::fs::remove_file(&path) {
                Ok(()) => report.changed.push((*rel).clone()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => report.formats[i].error = Some(HostError::io(path, e)),
            }
        }
        for rel in stale {
            remove_empty_parents(&target.dir, rel);
        }
        if report.formats[i].error.is_none() {
            target.written = files;
            target.earlier.files.clear();
        }
    }
}

/// Removes the directories of the file `rel`, which is gone, below `dir`,
/// as far as they are empty. Links stay: on Windows, one is removed whatever
/// is in the directory that it names.
fn remove_empty_parents(dir: &Path, rel: &str) {
    let parents = Path::new(rel).ancestors().skip(1);
    for parent in parents.filter(|parent| !parent.as_os_str().is_empty()) {
        let parent = dir.join(parent);
        let is_link = match std::fs::symlink_metadata(&parent) {
            Ok(metadata) => metadata.is_symlink(),
            // Gone with another file.
            Err(_) => continue,
        };
        if is_link || std::fs::remove_dir(&parent).is_err() {
            break;
        }
    }
}

/// Writes the files of one format. Returns the digest of each that is its
/// own, and how many were copied.
fn write_one(
    target: &Target,
    made: Made,
    source_dir: &Path,
    prefix: Option<&str>,
    owners: &mut Owners,
    report: &mut BuildReport,
) -> Result<(HashMap<String, blake3::Hash>, usize), HostError> {
    let mut current = HashMap::new();
    let copied_count = made.assets.len();
    let copies = made.assets.into_iter().map(|rel| {
        let from = source_dir.join(&rel);
        let bytes = std::fs::read(&from).map_err(|e| HostError::io(&from, e))?;
        Ok::<_, HostError>(Output {
            path: match prefix {
                Some(prefix) => format!("{prefix}/{rel}"),
                None => rel.clone(),
            },
            bytes,
            writer: copied(&rel),
        })
    });
    for output in made.outputs.into_iter().map(Ok).chain(copies) {
        let Output {
            path,
            bytes,
            writer,
        } = output?;
        let digest = blake3::hash(&bytes);
        // Of this format's own clashes, the run has told.
        let other = match current.get(&path) {
            Some(_) => None,
            None => owners.get(&(target.dir.clone(), path.clone())),
        };
        if let Some((earlier, known)) = other {
            // The same file is no clash: both copied it, say.
            if *known == digest {
                current.insert(path, digest);
            } else {
                report.diagnostics.push(clash(&path, earlier, &writer));
            }
            continue;
        }
        if write_if_changed(&target.dir, &path, &bytes, &target.written, &mut current)? {
            report.changed.push(path.clone());
        }
        owners.insert((target.dir.clone(), path.clone()), (writer, digest));
        report.written.push(path);
    }
    Ok((current, copied_count))
}

/// Records what the formats that were made wrote in the output manifest.
pub(crate) fn record(targets: &[Target], root: &Path, prefix: &str, report: &BuildReport) {
    for (target, of) in targets.iter().zip(&report.formats) {
        if of.error.is_none() {
            manifest::write(
                root,
                &target.dir,
                prefix,
                &target.format,
                target.written.keys(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use lsdocs_plugin_sdk::protocol::{
        Builtins as Syntax, ParseParams, ParseResult, RenderFormat, RenderResult, Stage,
    };
    use lsdocs_plugin_sdk::{
        Collection, Context, DocumentOutput, FILES, Hook, InspectDocument, PAGES, Parser, Plugin,
        PluginError, PluginResult, ProjectOutput, RenderResultExt, Renderer, Rewrite,
        RewriteDocument, RunProject,
    };

    use super::*;
    use crate::{BuildOptions, Builtins, Session};

    /// Reads a `.txt` file as the metadata `body`.
    struct Txt;

    impl Parser for Txt {
        fn extensions(&self) -> Vec<String> {
            vec!["txt".into()]
        }
        fn builtins(&self) -> Syntax {
            Syntax::default()
        }
        async fn parse(&self, params: ParseParams, _: &Context) -> PluginResult<ParseResult> {
            let mut document = Document::new(params.source);
            document
                .metadata
                .insert("body".into(), params.text.trim().into());
            Ok(ParseResult {
                document,
                ..ParseResult::default()
            })
        }
    }

    fn txt() -> Plugin {
        Plugin::new("txt", "0").parser(Txt).cacheable()
    }

    fn body(document: &Document) -> String {
        let body = document.metadata.get("body").and_then(|b| b.as_str());
        body.unwrap_or("nothing").to_owned()
    }

    /// The bodies of all documents, which renderers write in each page.
    const BODIES: Collection<String> = Collection::new("bodies");

    struct Bodies;

    impl InspectDocument for Bodies {
        async fn run(
            &self,
            doc: &Document,
            out: &mut DocumentOutput,
            _: &Context,
        ) -> PluginResult<()> {
            out.add(&BODIES, body(doc))
        }
    }

    fn bodies() -> Plugin {
        Plugin::new("bodies", "0")
            .hook(
                Hook::document("bodies", Stage::Layout)
                    .reads_metadata(&["body"])
                    .writes(&BODIES),
                Bodies,
            )
            .cacheable()
    }

    /// Renders pages of the format `name`, as files `.{extension}`.
    struct Pages {
        name: &'static str,
        extension: &'static str,
        separate: bool,
    }

    impl Renderer for Pages {
        fn formats(&self) -> Vec<RenderFormat> {
            vec![RenderFormat {
                separate: self.separate,
                ..self.name.into()
            }]
        }
        fn reads(&self) -> Vec<Data> {
            vec![BODIES.data()]
        }
        async fn render(&self, params: RenderParams, ctx: &Context) -> PluginResult<RenderResult> {
            let all = ctx.entries(&BODIES)?;
            let all: Vec<&str> = all.iter().map(|e| e.value.as_str()).collect();
            let text = format!(
                "{}: {} of {}",
                self.name,
                body(&params.document),
                all.join(",")
            );
            Ok(RenderResult {
                output: text.into_bytes(),
                extension: self.extension.into(),
                ..RenderResult::default()
            })
        }
    }

    fn html() -> Plugin {
        Plugin::new("html", "0")
            .renderer(Pages {
                name: "html",
                extension: "html",
                separate: false,
            })
            .cacheable()
    }

    fn latex() -> Plugin {
        Plugin::new("latex", "0").renderer(Pages {
            name: "latex",
            extension: "tex",
            separate: true,
        })
    }

    /// A page in the book, which its index hook binds.
    const BOOK: Collection<String> = Collection::new("pdf-pages");

    /// Renders the format `pdf`, a book.
    struct Book;

    impl Renderer for Book {
        fn formats(&self) -> Vec<RenderFormat> {
            vec![RenderFormat {
                pages: false,
                ..RenderFormat::from("pdf")
            }]
        }
        fn writes(&self) -> Vec<Data> {
            vec![BOOK.data()]
        }
        async fn render(&self, params: RenderParams, _: &Context) -> PluginResult<RenderResult> {
            let mut result = RenderResult::default();
            result.add(&BOOK, body(&params.document))?;
            Ok(result)
        }
    }

    /// Writes the book, or fails if its static says so.
    struct Bind(Option<&'static AtomicBool>);

    impl RunProject for Bind {
        async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            if self.0.is_some_and(|fails| fails.load(Ordering::SeqCst)) {
                return Err(PluginError::new("the press is broken"));
            }
            let pages = ctx.entries(&BOOK)?;
            let pages: Vec<&str> = pages.iter().map(|e| e.value.as_str()).collect();
            let text = format!("pdf: {}", pages.join(","));
            out.add(
                &FILES,
                FileEntry::new("book.pdf", FileContent::Bytes(text.into_bytes())),
            )
        }
    }

    fn book(fails: Option<&'static AtomicBool>) -> Plugin {
        Plugin::new("pdf", "0")
            .renderer(Book)
            .hook(
                Hook::project("bind", Stage::Index)
                    .reads(&BOOK)
                    .writes(&FILES)
                    .formats(&["pdf"]),
                Bind(fails),
            )
            .cacheable()
    }

    fn pdf() -> Plugin {
        book(None)
    }

    /// Drops the text of `b.txt` in print.
    struct Strip;

    impl RewriteDocument for Strip {
        async fn run(
            &self,
            doc: &mut Document,
            _: &mut DocumentOutput<Rewrite>,
            ctx: &Context,
        ) -> PluginResult<()> {
            if ctx.format()?.name != "html" && doc.source == "b.txt" {
                doc.metadata.remove("body");
            }
            Ok(())
        }
    }

    fn strip() -> Plugin {
        Plugin::new("strip", "0")
            .hook(
                Hook::document("strip", Stage::Edit)
                    .writes_all_nodes()
                    .writes_metadata(&["body"])
                    .reads_format(),
                Strip,
            )
            .cacheable()
    }

    /// Writes the file `name` with the number of pages.
    struct Sitemap;

    impl RunProject for Sitemap {
        async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
            let pages = ctx.entries(&PAGES)?.len();
            out.add(
                &FILES,
                FileEntry::new(
                    "sitemap.xml",
                    FileContent::Bytes(pages.to_string().into_bytes()),
                ),
            )
        }
    }

    fn sitemap() -> Plugin {
        Plugin::new("sitemap", "0").hook(
            Hook::project("sitemap", Stage::Index)
                .reads(&PAGES)
                .writes(&FILES),
            Sitemap,
        )
    }

    type Builtin = (&'static str, fn() -> Plugin);

    const ALL: [Builtin; 6] = [
        ("txt", txt),
        ("bodies", bodies),
        ("strip", strip),
        ("html", html),
        ("pdf", pdf),
        ("sitemap", sitemap),
    ];

    /// A project with `docs/a.txt`, `docs/b.txt` and `docs/logo.svg`,
    /// deleted when dropped.
    struct Project(PathBuf);

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Project {
        fn new(tag: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("lsdocs-formats-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let project = Self(root);
            project.write("docs/a.txt", "a");
            project.write("docs/b.txt", "b");
            project.write("docs/logo.svg", "logo");
            project
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        async fn session(&self, plugins: &[Builtin], formats: &[&str], cache: bool) -> Session {
            let mut builtins = Builtins::new();
            for (name, make) in plugins {
                builtins = builtins.with(*name, *make);
            }
            let plugins = plugins
                .iter()
                .map(|(name, _)| lsdocs_config::Plugin {
                    name: (*name).into(),
                    launch: lsdocs_config::Launch::Builtin {
                        name: (*name).into(),
                    },
                    files: Vec::new(),
                    overrides: Vec::new(),
                })
                .collect();
            let config = lsdocs_config::Config {
                name: None,
                version: None,
                title: None,
                base_url: None,
                source_dir: "docs".into(),
                output_dir: "out".into(),
                versioning: None,
                plugins,
            };
            let options = BuildOptions {
                cache,
                output: true,
                formats: formats.iter().map(|&f| f.to_owned()).collect(),
            };
            Session::start(config, &self.0, &builtins, &options)
                .await
                .unwrap()
        }

        /// Builds in a session of its own, within a time limit.
        async fn build(&self, plugins: &[Builtin], formats: &[&str], cache: bool) -> BuildReport {
            let mut session = self.session(plugins, formats, cache).await;
            let report = tokio::time::timeout(Duration::from_secs(20), session.build())
                .await
                .expect("the build did not finish in time")
                .unwrap();
            session.stop().await;
            report
        }

        fn read(&self, path: &str) -> Option<String> {
            std::fs::read_to_string(self.0.join(path)).ok()
        }

        /// Every file under `dir`, with its text.
        fn files(&self, dir: &str) -> BTreeMap<String, String> {
            fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
                for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        walk(base, &path, out);
                    } else {
                        let rel = path.strip_prefix(base).unwrap().to_string_lossy();
                        let text = std::fs::read_to_string(&path).unwrap();
                        out.insert(rel.replace('\\', "/"), text);
                    }
                }
            }
            let mut out = BTreeMap::new();
            let dir = self.0.join(dir);
            walk(&dir, &dir, &mut out);
            out
        }
    }

    fn messages(report: &BuildReport) -> Vec<&str> {
        report
            .diagnostics
            .iter()
            .map(|d| d.message.as_str())
            .collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn two_formats_are_as_two_builds() {
        let apart = Project::new("apart");
        apart.build(&ALL, &["html"], true).await;
        let html = apart.files("out");
        std::fs::remove_dir_all(apart.0.join("out")).unwrap();
        apart.build(&ALL, &["pdf"], true).await;
        let mut both = html;
        both.extend(apart.files("out"));

        for cache in [true, false] {
            let together = Project::new(&format!("together-{cache}"));
            let report = together.build(&ALL, &["html", "pdf"], cache).await;
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            assert_eq!(together.files("out"), both);
            // A hook that drops a document's text in print leaves the
            // collection that HTML reads.
            assert_eq!(both["a.html"], "html: a of a,b");
            assert_eq!(both["b.html"], "html: b of a,b");
            assert_eq!(both["book.pdf"], "pdf: a,nothing");
            let of: Vec<_> = report
                .formats
                .iter()
                .map(|f| (f.name.as_str(), f.documents, f.assets, f.written))
                .collect();
            assert_eq!(of, [("html", 2, 1, 4), ("pdf", 2, 0, 1)]);
            assert_eq!(report.formats[1].output_dir, together.0.join("out"));
            assert_eq!(report.documents, 2);
            assert_eq!(report.written.len(), 5);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn formats_overlap() {
        static STARTED: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

        /// Waits for the renderer of the other format to have started.
        struct Meet(usize);

        impl Renderer for Meet {
            fn formats(&self) -> Vec<RenderFormat> {
                vec![["html", "pdf"][self.0].into()]
            }
            async fn render(&self, _: RenderParams, _: &Context) -> PluginResult<RenderResult> {
                STARTED[self.0].store(true, Ordering::SeqCst);
                for _ in 0..1000 {
                    if STARTED[1 - self.0].load(Ordering::SeqCst) {
                        return Ok(RenderResult {
                            extension: ["html", "pdf"][self.0].into(),
                            ..RenderResult::default()
                        });
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                Err(PluginError::new("the other format never started"))
            }
        }

        let project = Project::new("overlap");
        let plugins: [Builtin; 3] = [
            ("txt", txt),
            ("one", || Plugin::new("one", "0").renderer(Meet(0))),
            ("two", || Plugin::new("two", "0").renderer(Meet(1))),
        ];
        let report = project.build(&plugins, &["html", "pdf"], false).await;
        assert!(!report.has_errors(), "{:?}", report.formats);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn shared_work_is_done_once() {
        static RUNS: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

        struct Count(usize);

        impl InspectDocument for Count {
            async fn run(
                &self,
                _: &Document,
                _: &mut DocumentOutput,
                _: &Context,
            ) -> PluginResult<()> {
                RUNS[self.0].fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(10)).await;
                Ok(())
            }
        }

        fn count() -> Plugin {
            Plugin::new("count", "0")
                .hook(Hook::document("shared", Stage::Layout), Count(0))
                .hook(
                    Hook::document("own", Stage::Layout).reads_format(),
                    Count(1),
                )
                .cacheable()
        }

        let plugins: [Builtin; 5] = [
            ("txt", txt),
            ("bodies", bodies),
            ("count", count),
            ("html", html),
            ("pdf", pdf),
        ];
        for cache in [true, false] {
            let project = Project::new(&format!("once-{cache}"));
            let mut session = project.session(&plugins, &["html", "pdf"], cache).await;
            let report = session.build().await.unwrap();
            let runs = || RUNS.each_ref().map(|n| n.swap(0, Ordering::SeqCst));
            // Two documents, each in two formats.
            assert_eq!(runs(), [2, 4], "cache: {cache}");
            // What one format made for the other is no result of an earlier
            // build.
            assert_eq!(report.cached, 0);
            let report = session.build().await.unwrap();
            if cache {
                assert_eq!(runs(), [0, 0]);
                assert!(report.cached > 0);
            } else {
                assert_eq!(runs(), [2, 4]);
                assert_eq!(report.cached, 0);
            }
            session.stop().await;
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn one_fails_the_other_is_written() {
        static FAILS: AtomicBool = AtomicBool::new(false);

        let plugins: [Builtin; 4] = [
            ("txt", txt),
            ("bodies", bodies),
            ("html", html),
            ("pdf", || book(Some(&FAILS))),
        ];
        let project = Project::new("fails");
        let mut session = project.session(&plugins, &["html", "pdf"], true).await;
        session.build().await.unwrap();
        FAILS.store(true, Ordering::SeqCst);
        let check = |report: &BuildReport| {
            assert!(report.has_errors());
            assert!(report.formats[0].error.is_none());
            let error = report.formats[1].error.as_ref().unwrap().to_string();
            assert!(error.contains("the press is broken"), "{error}");
            assert_eq!(project.read("out/book.pdf").unwrap(), "pdf: a,b");
        };
        project.write("docs/a.txt", "new");
        check(&session.build().await.unwrap());
        session.stop().await;
        assert_eq!(project.read("out/a.html").unwrap(), "html: new of new,b");
        // In another session, which knows the files from the manifest.
        project.write("docs/a.txt", "newer");
        std::fs::remove_file(project.0.join("docs/b.txt")).unwrap();
        check(&project.build(&plugins, &["html", "pdf"], true).await);
        assert_eq!(project.read("out/a.html").unwrap(), "html: newer of newer");
        assert_eq!(project.read("out/b.html"), None);
        // Alone, its error is the build's.
        let mut session = project.session(&plugins, &["pdf"], true).await;
        let error = session.build().await.unwrap_err().to_string();
        assert!(error.contains("the press is broken"), "{error}");
        session.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_same_warning_once() {
        struct Warn;

        impl InspectDocument for Warn {
            async fn run(
                &self,
                doc: &Document,
                out: &mut DocumentOutput,
                ctx: &Context,
            ) -> PluginResult<()> {
                if doc.source != "a.txt" {
                    return Ok(());
                }
                out.diagnostic(Diagnostic {
                    message: "both".into(),
                    ..Diagnostic::default()
                });
                if ctx.format()?.name == "pdf" {
                    out.diagnostic(Diagnostic {
                        message: "print".into(),
                        ..Diagnostic::default()
                    });
                }
                Ok(())
            }
        }

        let plugins: [Builtin; 5] = [
            ("txt", txt),
            ("bodies", bodies),
            ("warn", || {
                Plugin::new("warn", "0")
                    .hook(Hook::document("warn", Stage::Layout).reads_format(), Warn)
            }),
            ("html", html),
            ("pdf", pdf),
        ];
        let project = Project::new("warnings");
        let report = project.build(&plugins, &["html", "pdf"], true).await;
        assert_eq!(messages(&report), ["both", "print (pdf)"]);
        let report = project.build(&plugins, &["pdf"], true).await;
        assert_eq!(messages(&report), ["both", "print"]);
    }

    /// Two formats that write the same paths, of which HTML is slow.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_first_named_has_the_path() {
        struct Slow;

        impl Renderer for Slow {
            fn formats(&self) -> Vec<RenderFormat> {
                vec!["html".into()]
            }
            async fn render(&self, _: RenderParams, _: &Context) -> PluginResult<RenderResult> {
                tokio::time::sleep(Duration::from_millis(50)).await;
                Ok(RenderResult {
                    output: b"slow".to_vec(),
                    extension: "pdf".into(),
                    ..RenderResult::default()
                })
            }
        }

        let plugins: [Builtin; 4] = [
            ("txt", txt),
            ("bodies", bodies),
            ("slow", || Plugin::new("slow", "0").renderer(Slow)),
            ("quick", || {
                Plugin::new("quick", "0").renderer(Pages {
                    name: "pdf",
                    extension: "pdf",
                    separate: false,
                })
            }),
        ];
        for (formats, text, writers) in [
            (["html", "pdf"], "slow", ["slow", "quick"]),
            (["pdf", "html"], "pdf: a of a,b", ["quick", "slow"]),
        ] {
            let project = Project::new(&format!("path-{}", formats[0]));
            let report = project.build(&plugins, &formats, false).await;
            assert_eq!(project.read("out/a.pdf").unwrap(), text);
            let [first, second] = writers;
            assert_eq!(
                messages(&report),
                ["a", "b"].map(|page| format!(
                    "`{page}.pdf` is written by both {first} (the page of `{page}.txt`) and \
                     {second} (the page of `{page}.txt`)"
                ))
            );
            assert!(report.has_errors());
            // The copied file is the same in both.
            assert_eq!(project.read("out/logo.svg").unwrap(), "logo");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_book_has_only_its_own_files() {
        let project = Project::new("book");
        let report = project.build(&ALL, &["pdf"], true).await;
        let files = project.files("out");
        assert_eq!(files.keys().collect::<Vec<_>>(), ["book.pdf"]);
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(report.formats[0].documents, 2);
    }

    /// An index hook that reads `files` has what was written before render.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn its_index_hook_reads_them() {
        struct Font;

        impl RunProject for Font {
            async fn run(&self, out: &mut ProjectOutput, _: &Context) -> PluginResult<()> {
                out.add(
                    &FILES,
                    FileEntry::new("font.ttf", FileContent::Bytes(b"font".to_vec())),
                )
            }
        }

        struct List;

        impl RunProject for List {
            async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
                let files = ctx.entries(&FILES)?;
                let files: Vec<&str> = files.iter().map(|e| e.value.path.as_str()).collect();
                let text = files.join(",").into_bytes();
                out.add(&FILES, FileEntry::new("book.pdf", FileContent::Bytes(text)))
            }
        }

        let plugins: [Builtin; 4] = [
            ("txt", txt),
            ("font", || {
                Plugin::new("font", "0")
                    .hook(Hook::project("font", Stage::Layout).writes(&FILES), Font)
            }),
            ("pdf", || {
                Plugin::new("pdf", "0").renderer(Book).hook(
                    Hook::project("list", Stage::Index)
                        .reads(&FILES)
                        .reads(&BOOK)
                        .writes(&FILES),
                    List,
                )
            }),
            ("sitemap", sitemap),
        ];
        let project = Project::new("reads-files");
        project.build(&plugins, &["pdf"], true).await;
        let files = project.files("out");
        assert_eq!(files.keys().collect::<Vec<_>>(), ["book.pdf"]);
        assert_eq!(files["book.pdf"], "font.ttf");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn separate_goes_beside() {
        let plugins: [Builtin; 4] = [
            ("txt", txt),
            ("bodies", bodies),
            ("html", html),
            ("latex", latex),
        ];
        let project = Project::new("separate");
        let report = project.build(&plugins, &["latex"], true).await;
        assert!(!project.0.join("out").exists());
        assert_eq!(report.formats[0].output_dir, project.0.join("out-latex"));
        let files = project.files("out-latex");
        assert_eq!(
            files.keys().collect::<Vec<_>>(),
            ["a.tex", "b.tex", "logo.svg"]
        );
        // In both directories the same path is no clash.
        let report = project.build(&plugins, &["html", "latex"], true).await;
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        assert_eq!(project.read("out/logo.svg").unwrap(), "logo");
        assert_eq!(project.files("out-latex"), files);
        assert_eq!(
            beside(Path::new("a/out/"), "latex"),
            Path::new("a/out-latex")
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn formats_keep_each_others_files() {
        let project = Project::new("keep");
        project.build(&ALL, &["html"], true).await;
        project.build(&ALL, &["pdf"], true).await;
        assert!(project.read("out/a.html").is_some());
        std::fs::remove_file(project.0.join("docs/b.txt")).unwrap();
        project.build(&ALL, &["html"], true).await;
        assert_eq!(project.read("out/b.html"), None);
        assert_eq!(project.read("out/book.pdf").unwrap(), "pdf: a,nothing");
        // Together, what both had and neither writes now goes.
        let both: [Builtin; 4] = [
            ("txt", txt),
            ("bodies", bodies),
            ("html", html),
            ("paper", || {
                Plugin::new("paper", "0").renderer(Pages {
                    name: "paper",
                    extension: "paper",
                    separate: false,
                })
            }),
        ];
        let project = Project::new("keep-both");
        project.build(&both, &["html", "paper"], true).await;
        assert!(project.read("out/logo.svg").is_some());
        std::fs::remove_file(project.0.join("docs/logo.svg")).unwrap();
        project.build(&both, &["paper"], true).await;
        assert!(project.read("out/logo.svg").is_some());
        project.build(&both, &["html"], true).await;
        assert_eq!(project.read("out/logo.svg"), None);
        project.write("docs/logo.svg", "logo");
        let mut session = project.session(&both, &["html", "paper"], true).await;
        session.build().await.unwrap();
        std::fs::remove_file(project.0.join("docs/logo.svg")).unwrap();
        session.build().await.unwrap();
        session.stop().await;
        assert_eq!(project.read("out/logo.svg"), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_build_of_pdf_keeps_htmls_cache() {
        let project = Project::new("cache");
        project.build(&ALL, &["html"], true).await;
        let all = project.build(&ALL, &["html"], true).await.cached;
        assert!(all > 0);
        project.write(".lsdocs-cache/00.msgpack", "of a format nobody renders");
        let used = project.read(".lsdocs-cache/used.json").unwrap();
        project.write(
            ".lsdocs-cache/used.json",
            &used.replacen('{', r#"{"gone":["00"],"#, 1),
        );
        project.build(&ALL, &["pdf"], true).await;
        assert_eq!(project.read(".lsdocs-cache/00.msgpack"), None);
        assert_eq!(project.build(&ALL, &["html"], true).await.cached, all);
        // What HTML no longer uses is deleted, and the book's stays.
        let count = || {
            std::fs::read_dir(project.0.join(".lsdocs-cache"))
                .unwrap()
                .flatten()
                .filter(|e| e.path().extension().is_some_and(|e| e == "msgpack"))
                .count()
        };
        let before = count();
        project.write("docs/a.txt", "other");
        project.build(&ALL, &["html", "pdf"], true).await;
        assert_eq!(count(), before);
    }

    /// Plugins that draw `custom:stamp`, which a `.txt` file's page has.
    mod stamps {
        use lsdocs_plugin_sdk::doctree::{Custom, Node};
        use lsdocs_plugin_sdk::draw::{Draw, Drawing};
        use lsdocs_plugin_sdk::protocol::{Defines, NodeDefinition};

        use super::*;

        /// What is in the key of [`plugin`], as its settings would be.
        pub static INK: AtomicUsize = AtomicUsize::new(0);

        /// Draws a stamp as the text of `ink.txt`.
        struct Stamp;

        impl Draw for Stamp {
            async fn draw(
                &self,
                _: &Custom,
                out: &mut Drawing,
                ctx: &Context,
            ) -> PluginResult<Option<Vec<Node>>> {
                out.depends_on("ink.txt");
                let root = ctx.project().root.clone().unwrap_or_default();
                let ink = std::fs::read_to_string(Path::new(&root).join("ink.txt"))
                    .map_err(|e| PluginError::new(e.to_string()))?;
                Ok(Some(vec![out.raw(ink)]))
            }
        }

        struct AddStamp;

        impl RewriteDocument for AddStamp {
            async fn run(
                &self,
                doc: &mut Document,
                _: &mut DocumentOutput<Rewrite>,
                _: &Context,
            ) -> PluginResult<()> {
                doc.children.push(Node::Custom(Custom {
                    kind: "stamp".into(),
                    ..Custom::default()
                }));
                Ok(())
            }
        }

        /// The plugin, which may not be cached.
        pub fn uncached() -> Plugin {
            Plugin::new("stamp", "0")
                .defines(|_| Defines {
                    nodes: ["custom:stamp", "custom:mark"]
                        .map(|name| NodeDefinition {
                            name: name.into(),
                            ..NodeDefinition::default()
                        })
                        .into(),
                    ..Defines::default()
                })
                .hook(
                    Hook::document("stamp", Stage::Edit).writes_all_nodes(),
                    AddStamp,
                )
                .draw("stamp", &["html"], Stamp)
                .draw("mark", &["html"], Stamp)
        }

        pub fn plugin() -> Plugin {
            uncached().cache_key(|_| Some(INK.load(Ordering::SeqCst).to_string()))
        }

        /// Renders the raw nodes of a page, and counts in its static.
        pub struct Count(pub &'static str, pub &'static AtomicUsize);

        impl Renderer for Count {
            fn formats(&self) -> Vec<RenderFormat> {
                vec![self.0.into()]
            }
            async fn render(
                &self,
                params: RenderParams,
                _: &Context,
            ) -> PluginResult<RenderResult> {
                self.1.fetch_add(1, Ordering::SeqCst);
                let mut output = String::new();
                for node in params.document.descendants() {
                    if let Node::Raw(raw) = node {
                        output.push_str(&raw.value);
                    }
                }
                Ok(RenderResult {
                    output: output.into_bytes(),
                    extension: self.0.into(),
                    ..RenderResult::default()
                })
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_drawing_plugins_settings_are_in_the_key() {
        static RENDERS: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
        let renders = || RENDERS.each_ref().map(|n| n.swap(0, Ordering::SeqCst));

        let mut plugins: [Builtin; 4] = [
            ("txt", txt),
            ("stamp", stamps::plugin),
            ("html", || {
                Plugin::new("html", "0")
                    .renderer(stamps::Count("html", &RENDERS[0]))
                    .cacheable()
            }),
            ("other", || {
                Plugin::new("other", "0")
                    .renderer(stamps::Count("other", &RENDERS[1]))
                    .cacheable()
            }),
        ];
        let project = Project::new("stamps");
        project.write("ink.txt", "red");
        let formats = ["html", "other"];
        project.build(&plugins, &formats, true).await;
        assert_eq!(project.read("out/a.html").unwrap(), "red");
        assert_eq!(project.read("out/a.other").unwrap(), "");
        assert_eq!(renders(), [2, 2]);
        project.build(&plugins, &formats, true).await;
        assert_eq!(renders(), [0, 0]);

        // Its settings: only the pages of the format it draws in.
        stamps::INK.store(1, Ordering::SeqCst);
        project.build(&plugins, &formats, true).await;
        assert_eq!(renders(), [2, 0]);

        // A file it read.
        project.write("ink.txt", "blue");
        project.build(&plugins, &formats, true).await;
        assert_eq!(project.read("out/a.html").unwrap(), "blue");
        assert_eq!(renders(), [2, 0]);

        // One that may not be cached.
        plugins[1].1 = stamps::uncached;
        project.build(&plugins, &formats, true).await;
        renders();
        project.build(&plugins, &formats, true).await;
        assert_eq!(renders(), [2, 0]);
    }

    #[tokio::test]
    async fn a_page_needs_an_extension() {
        struct Bare;
        impl Renderer for Bare {
            fn formats(&self) -> Vec<RenderFormat> {
                vec!["html".into()]
            }
            async fn render(&self, _: RenderParams, _: &Context) -> PluginResult<RenderResult> {
                Ok(RenderResult::default())
            }
        }
        let project = Project::new("no-extension");
        let plugins: [Builtin; 2] = [
            ("txt", txt),
            ("bare", || Plugin::new("bare", "0").renderer(Bare)),
        ];
        let report = project.build(&plugins, &["html"], true).await;
        assert!(report.has_errors());
        let messages: Vec<_> = report.diagnostics.iter().map(|d| &d.message).collect();
        assert_eq!(
            messages[0], "bare/render gave no `extension` for the page",
            "{messages:?}"
        );
    }

    /// Of two plugins that draw a kind, the one whose definition counts
    /// draws it: a page is made again when that changes.
    #[tokio::test]
    async fn who_draws_a_kind_is_in_the_key() {
        use lsdocs_plugin_sdk::doctree::{Custom, Node};
        use lsdocs_plugin_sdk::draw::{Draw, Drawing};
        use lsdocs_plugin_sdk::protocol::{Defines, NodeDefinition};

        struct Initial;
        impl Draw for Initial {
            async fn draw(
                &self,
                _: &Custom,
                out: &mut Drawing,
                _: &Context,
            ) -> PluginResult<Option<Vec<Node>>> {
                Ok(Some(vec![out.raw("second")]))
            }
        }
        // One plugin, by its cache key. It always draws some kind.
        fn drawing(kinds: &'static [&'static str]) -> Plugin {
            let nodes = kinds.iter().map(|kind| NodeDefinition {
                name: format!("custom:{kind}"),
                is_override: true,
                ..NodeDefinition::default()
            });
            let defines = Defines {
                nodes: nodes.collect(),
                ..Defines::default()
            };
            let plugin = Plugin::new("second", "0")
                .defines(move |_| defines.clone())
                .cacheable();
            kinds
                .iter()
                .fold(plugin, |plugin, kind| plugin.draw(kind, &["html"], Initial))
        }
        static RENDERS: AtomicUsize = AtomicUsize::new(0);
        let mut plugins: [Builtin; 4] = [
            ("txt", txt),
            ("stamp", stamps::plugin),
            ("second", || drawing(&["seal"])),
            ("html", || {
                Plugin::new("html", "0")
                    .renderer(stamps::Count("html", &RENDERS))
                    .cacheable()
            }),
        ];
        let project = Project::new("who-draws");
        project.write("ink.txt", "red");
        project.build(&plugins, &["html"], true).await;
        assert_eq!(project.read("out/a.html").unwrap(), "red");
        plugins[2].1 = || drawing(&["seal", "stamp"]);
        project.build(&plugins, &["html"], true).await;
        assert_eq!(project.read("out/a.html").unwrap(), "second");
    }

    /// A plugin skips the entries nobody reads; once someone does, its
    /// results are made again.
    #[tokio::test]
    async fn a_new_reader_gets_the_entries() {
        const WORDS: Collection<String> = Collection::new("words");
        struct Words;
        impl InspectDocument for Words {
            async fn run(
                &self,
                doc: &Document,
                out: &mut DocumentOutput,
                ctx: &Context,
            ) -> PluginResult<()> {
                if ctx.is_unread(&WORDS) {
                    return Ok(());
                }
                out.add(&WORDS, doc.source.clone())
            }
        }
        struct List;
        impl RunProject for List {
            async fn run(&self, out: &mut ProjectOutput, ctx: &Context) -> PluginResult<()> {
                let words: Vec<String> = ctx
                    .entries(&WORDS)?
                    .iter()
                    .map(|e| e.value.clone())
                    .collect();
                out.add(
                    &FILES,
                    FileEntry::new("words", FileContent::Bytes(words.join(" ").into_bytes())),
                )
            }
        }
        let words: Builtin = ("words", || {
            Plugin::new("words", "0")
                .hook(Hook::document("words", Stage::Layout).writes(&WORDS), Words)
                .cacheable()
        });
        let list: Builtin = ("list", || {
            Plugin::new("list", "0").hook(
                Hook::project("list", Stage::Index)
                    .reads(&WORDS)
                    .writes(&FILES),
                List,
            )
        });
        let html: Builtin = ("html", || {
            static RENDERS: AtomicUsize = AtomicUsize::new(0);
            Plugin::new("html", "0").renderer(stamps::Count("html", &RENDERS))
        });
        let project = Project::new("new-reader");
        project
            .build(&[("txt", txt), words, html], &["html"], true)
            .await;
        project
            .build(&[("txt", txt), words, html, list], &["html"], true)
            .await;
        assert!(project.read("out/words").unwrap().contains("a.txt"));
    }
}
