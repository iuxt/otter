//! Embedded Git for libraries. No Git executable, hooks or credential helpers.
use anyhow::{Context, Result, ensure};
use git2::{Index, IndexEntry, IndexTime, Oid, Repository, Signature};
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, BTreeSet, HashMap}, path::{Component, Path, PathBuf}};
use crate::manifest::{Manifest, NOTES};
use crate::store::{ManifestUpgrade, DRAWING, INTERNAL, RESOURCE_DIRS, Store};

mod lfs;
mod transport;
mod changes;
mod settings;
mod staging;
mod status_cache;
mod sync;
mod merge;
pub use merge::{Diverged, DraftConflict, MergeChoice, MergeConflict, MergeKind, MergePlan, MergeSide, PullPlan, PullResult, PullUpdate};
pub use changes::{ChangeDocument, ChangePreview, CommitRange, HistoryEntry, HistoryPage, RemoteDiff, RevisionFile, SourceDiff};
pub use lfs::Pointer;
pub use staging::{CommitPlan, DiscardPlan};
pub(crate) use staging::CommitScope;
pub use status_cache::StatusCache;
pub use sync::CommitAndPush;
#[cfg(test)] mod tests;

const PULL_REFLOG: &str = "Otter: fast-forward";
pub const MANIFEST: &str = crate::manifest::FILE;
const RULE_FILES: [&str; 2] = [".gitattributes", ".gitignore"];

fn asset_attributes() -> impl Iterator<Item = String> {
    RESOURCE_DIRS.into_iter().map(|dir| format!("/{dir}/** filter=lfs diff=lfs merge=lfs -text"))
}

fn is_asset_path(path: &str) -> bool {
    path.split_once('/').is_some_and(|(dir, _)| RESOURCE_DIRS.contains(&dir))
}

fn is_xml_note(path: &str) -> bool {
    path.split_once('/').is_some_and(|(dir, file)| dir == NOTES && file.ends_with(".xml"))
}

// The index may also contain files staged by an external Git client. Missing
// from our synthetic worktree only means deleted for paths we actually scan.
fn managed_path(path: &str) -> bool {
    path == MANIFEST || RULE_FILES.contains(&path) || changes::managed_asset(path)
        || is_xml_note(path) && changes::owner(path).is_some_and(|id| uuid::Uuid::parse_str(id).is_ok_and(|u| u.to_string() == id))
}

fn with_rules(name: &str, mut text: String) -> String {
    let additions = if name == ".gitattributes" { asset_attributes().collect::<Vec<_>>().join("\n") }
        else { ".DS_Store\n.otter/\n.*.tmp\nmetadata.json.bak\n".into() };
    for line in additions.lines() {
        if text.lines().any(|existing| existing == line) { continue }
        if !text.is_empty() && !text.ends_with('\n') { text.push('\n'); }
        text.push_str(line); text.push('\n');
    }
    text
}

pub(crate) fn write_rules(root: &Path, names: &[&str]) -> Result<()> {
    for &name in names {
        let path = safe_path(root, name)?;
        let text = if path.exists() { std::fs::read_to_string(&path)? } else { String::new() };
        let updated = with_rules(name, text.clone());
        if updated != text { crate::store::write_atomic(&path, updated.as_bytes())?; }
    }
    Ok(())
}

pub fn is_internal_path(path: &str) -> bool {
    path.split('/').next().is_some_and(|dir| dir.eq_ignore_ascii_case(INTERNAL))
}

/// Passwords stay in memory; repository configuration contains no access token.
#[derive(Clone, Default)]
pub struct Auth { pub username: String, pub token: String, pub ssh_passphrase: String }
impl Auth {
    pub fn environment() -> Self { Self {
        username: std::env::var("OTTER_GIT_USERNAME").unwrap_or_else(|_| "git".into()),
        token: std::env::var("OTTER_GIT_TOKEN").unwrap_or_default(),
        ssh_passphrase: std::env::var("OTTER_GIT_SSH_PASSPHRASE").unwrap_or_default(),
    } }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub name: String, pub email: String, pub remote: String,
    #[serde(skip)] pub branch: String,
    pub lfs_url: String, pub ssh_key: String, pub lfs_ca_info: String,
    pub lfs_client_cert: String, pub lfs_client_key: String,
    pub auto_pull_minutes: u32,
}
#[derive(Clone, Debug)]
pub struct Change {
    pub path: String, pub document: Option<std::sync::Arc<ChangeDocument>>, pub kind: char, pub staged: bool, pub unstaged: bool, pub auto_restore: bool,
    pub discard: Option<std::sync::Arc<DiscardPlan>>,
}
#[derive(Clone, Debug, Default)]
pub struct Status { pub branch: String, pub remote: String, pub head: Option<String>, pub changes: Vec<Change>, pub ahead: usize, pub behind: usize, pub remote_diff: Option<RemoteDiff>, pub local_trees: Option<LocalTrees> }
impl Status {
    pub fn visible_changes(&self) -> impl Iterator<Item = &Change> { self.changes.iter().filter(|c| !c.auto_restore) }

    /// The initial manifest and Git rules of an empty library are safe to replace.
    pub fn has_local_edits(&self) -> bool {
        self.changes.iter().any(|c| if self.head.is_some() { !is_internal_path(&c.path) }
            else { c.path != MANIFEST && !RULE_FILES.contains(&c.path.as_str()) })
    }

    pub fn update_commit_counts(&mut self, counts: CommitCounts) {
        if self.branch == counts.branch && self.remote == counts.remote && self.head == counts.head {
            (self.ahead, self.behind) = (counts.ahead, counts.behind);
            self.remote_diff = counts.remote_diff;
        }
    }
}

pub struct CommitCounts { branch: String, remote: String, head: Option<String>, ahead: usize, behind: usize, remote_diff: Option<RemoteDiff> }
#[derive(Clone, Debug)]
pub struct Commit { pub id: String, pub message: String, pub author: String, pub time: i64 }

impl From<&git2::Commit<'_>> for Commit {
    fn from(c: &git2::Commit<'_>) -> Self {
        Self { id: c.id().to_string(), message: c.summary().ok().flatten().unwrap_or("").to_string(),
            author: c.author().name().unwrap_or("").to_string(), time: c.time().seconds() }
    }
}

pub struct LibraryRepo { root: PathBuf, repo: Repository }

#[derive(Clone)]
pub struct PreparedPull {
    root: PathBuf, config: Config, previous: Oid, target: Oid, local: LocalTrees,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTrees { index: Oid, working: Oid }

struct Worktree { id: Oid, placeholders: BTreeSet<String> }

impl LibraryRepo {
    pub fn check_location(root: &Path) -> Result<()> {
        let root = root.canonicalize()?;
        if let Ok(repo) = Repository::discover(&root) {
            ensure!(repo.workdir().and_then(|p| p.canonicalize().ok()).as_ref() == Some(&root), "文档库不能位于另一个 Git 仓库中");
            if let Ok(head) = repo.head() {
                let tree = head.peel_to_tree()?;
                // Before the first post-upgrade commit only HEAD still uses the old name.
                if tree.get_name(MANIFEST).is_none() {
                    let upgraded = safe_path(&root, MANIFEST)?.is_file() && ManifestUpgrade::SOURCES.iter().any(|source| {
                        tree.get_name(source.filename()).filter(|e| e.filemode() == 0o100644)
                            .and_then(|e| repo.find_blob(e.id()).ok()).is_some_and(|b| b.size() <= crate::manifest::MAX_BYTES
                                && source.convert(b.content().to_vec()).is_ok())
                    });
                    ensure!(upgraded, "已有 Git 仓库没有 metadata.json，请选择独立文档库");
                }
            }
        }
        if let Ok(meta) = root.join(".git").symlink_metadata() { ensure!(meta.is_dir() && !meta.file_type().is_symlink(), "文档库需要独立的 .git 目录"); }
        Ok(())
    }

    pub fn init(root: &Path) -> Result<Self> {
        let root = root.canonicalize()?;
        Self::check_location(&root)?;
        let existing = root.join(".git").is_dir().then(|| Repository::open(&root)).transpose()?;
        write_rules(&root, &RULE_FILES)?;
        let repo = if let Some(repo) = existing { repo } else {
            let mut options = git2::RepositoryInitOptions::new();
            options.initial_head("main").no_reinit(true).external_template(false);
            Repository::init_opts(&root, &options)?
        };
        Ok(Self { root, repo })
    }

    pub fn clone_into(remote: &str, root: &Path, auth: &Auth) -> Result<Self> {
        Self::clone_configured(&Config { remote: remote.to_string(), ..Default::default() }, root, auth)
    }

    pub fn clone_configured(config: &Config, root: &Path, auth: &Auth) -> Result<Self> {
        validate_remote(&config.remote)?;
        std::fs::create_dir_all(root)?;
        ensure!(std::fs::read_dir(root)?.next().is_none(), "克隆目标必须是空文件夹");
        Store::prepare_layout(root)?;
        let repo = Self::init(root)?;
        repo.configure(config)?;
        {
            let mut origin = repo.remote(config)?;
            let connection = origin.connect_auth(git2::Direction::Fetch, Some(callbacks(auth, config)), None)?;
            if let Ok(branch) = connection.default_branch() && let Ok(branch) = branch.as_str() { repo.repo.set_head(branch)?; }
        }
        repo.pull_with_log(auth, "Otter: clone")?;
        Store::prepare_layout(root)?;
        Ok(repo)
    }

    pub fn open(root: &Path) -> Result<Self> {
        Self::check_location(root)?;
        let repo = Repository::open(root)?;
        let root = root.canonicalize()?;
        ensure!(repo.workdir().and_then(|p| p.canonicalize().ok()).as_ref() == Some(&root), "Git 仓库根目录与文档库不一致");
        Ok(Self { root, repo })
    }

    fn manifest_files(&self) -> Result<BTreeSet<String>> {
        let bytes = crate::store::read_bounded(&safe_path(&self.root, MANIFEST)?, crate::manifest::MAX_BYTES as u64)?;
        let entries = manifest(&bytes)?;
        let mut files: BTreeSet<_> = [MANIFEST, ".gitattributes", ".gitignore"].into_iter().map(str::to_string).collect();
        files.extend(entries.into_keys());
        Ok(files)
    }

    fn files(&self) -> Result<BTreeSet<String>> {
        let mut files = self.manifest_files()?;
        for dir in RESOURCE_DIRS { collect(&self.root, dir, &mut files)?; }
        Ok(files)
    }

    // Only a body listed in the library can be deleted. After a purge its
    // last record may be in HEAD or in the index, so consult those lazily.
    fn path_filter(&self, head: Option<&git2::Tree<'_>>, staged: Option<Oid>) -> impl FnMut(&str) -> Result<bool> {
        let committed = head.and_then(|tree| tree.get_name(MANIFEST)).map(|e| e.id());
        let mut listed = None;
        let mut previous = None;
        move |path| {
            if ManifestUpgrade::is_previous(path) { return Ok(!safe_path(&self.root, path)?.try_exists()?) }
            if !managed_path(path) { return Ok(false) }
            if !is_xml_note(path) { return Ok(true) }
            if listed.is_none() { listed = Some(self.manifest_files()?); }
            if listed.as_ref().unwrap().contains(path) { return Ok(true) }
            if safe_path(&self.root, path)?.try_exists()? { return Ok(false) }
            let deleted = previous.get_or_insert_with(|| {
                [staged, committed].into_iter().flatten().filter_map(|id| {
                    manifest(self.repo.find_blob(id).ok()?.content()).ok()
                }).flat_map(BTreeMap::into_keys).collect::<BTreeSet<_>>()
            });
            Ok(deleted.contains(path))
        }
    }

    fn working_tree(&self, cache: bool) -> Result<Oid> { Ok(self.read_worktree(cache, None)?.id) }

    fn read_worktree(&self, cache: bool, mut status_cache: Option<&mut StatusCache>) -> Result<Worktree> {
        let mut index = Index::new()?;
        let mut placeholders = BTreeSet::new();
        let files = self.files()?;
        if let Some(cache) = &mut status_cache { cache.retain(&self.root, &files); }
        for path in files {
            let file = safe_path(&self.root, &path)?;
            if !file.try_exists()? { continue }
            let (entry, placeholder) = self.worktree_entry(&path, &file, cache, status_cache.as_deref_mut())?;
            index.add(&entry)?;
            if placeholder { placeholders.insert(path); }
        }
        Ok(Worktree { id: index.write_tree_to(&self.repo)?, placeholders })
    }

    fn worktree_entry(&self, path: &str, file: &Path, cache: bool, status: Option<&mut StatusCache>) -> Result<(IndexEntry, bool)> {
        let (content, placeholder) = if is_asset_path(path) {
            let lfs = lfs::Lfs::new(self.repo.path());
            let (pointer, placeholder) = if let Some(status) = status { status.pointer(path, file)? }
            else {
                use std::io::Seek;
                let mut file = std::fs::File::open(file)?;
                let (pointer, placeholder) = Pointer::inspect(&mut file)?;
                if cache && !placeholder {
                    file.rewind()?;
                    lfs.store_from(&pointer, file)?;
                }
                (pointer, placeholder)
            };
            if placeholder { lfs.copy_to(&pointer, &mut std::io::sink()).context("工作区存在未下载的 LFS 指针，未提交")?; }
            (pointer.text().into_bytes(), placeholder)
        } else { (crate::store::read_bounded(file, crate::store::EXPORT_FILE_LIMIT)?, false) };
        let id = self.repo.blob(&content)?;
        Ok((IndexEntry { ctime: IndexTime::new(0, 0), mtime: IndexTime::new(0, 0), dev: 0, ino: 0,
            mode: 0o100644, uid: 0, gid: 0, file_size: content.len() as u32, id, flags: 0, flags_extended: 0, path: path.as_bytes().to_vec() }, placeholder))
    }

    pub fn status(&self) -> Result<Status> { self.scan_status(None) }

    pub fn status_cached(&self, cache: &mut StatusCache) -> Result<Status> { self.scan_status(Some(cache)) }

    fn scan_status(&self, cache: Option<&mut StatusCache>) -> Result<Status> {
        let mut status = self.status_and_worktree(cache)?.0;
        let head = status.head.as_deref().and_then(|id| Oid::from_str(id).ok());
        if let Ok(counts) = self.commit_counts(status.remote.clone(), status.branch.clone(), head) { status.update_commit_counts(counts); }
        Ok(status)
    }

    fn commit_counts(&self, remote: String, branch: String, head: Option<Oid>) -> Result<CommitCounts> {
        let mut counts = CommitCounts { branch, remote, head: head.map(|id| id.to_string()), ahead: 0, behind: 0, remote_diff: None };
        let Some(tracking) = self.tracking_ref(&counts.remote, &counts.branch)? else { return Ok(counts) };
        let upstream = self.upstream(&tracking)?;
        (counts.ahead, counts.behind) = match (head, upstream) {
            (Some(head), Some(upstream)) => self.repo.graph_ahead_behind(head, upstream)?,
            (Some(id), None) | (None, Some(id)) => {
                let count = self.commit_count(id)?;
                if head.is_some() { (count, 0) } else { (0, count) }
            },
            (None, None) => (0, 0),
        };
        // A missing or expired comparison must not block local status or sync.
        counts.remote_diff = self.remote_diff(&counts.branch, head, upstream, counts.ahead, counts.behind).ok().flatten();
        Ok(counts)
    }

    fn commit_count(&self, id: Oid) -> Result<usize> {
        let mut walk = self.repo.revwalk()?; walk.push(id)?;
        Ok(walk.try_fold(0, |count, id| id.map(|_| count + 1))?)
    }

    fn upstream(&self, tracking: &str) -> Result<Option<Oid>> {
        match self.repo.refname_to_id(tracking) {
            Ok(id) => Ok(Some(id)),
            Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn status_and_worktree(&self, cache: Option<&mut StatusCache>) -> Result<(Status, Worktree)> {
        let config = self.config()?;
        let head = self.repo.head().ok().and_then(|h| h.peel_to_commit().ok());
        let before = head.as_ref().map(|c| c.tree()).transpose()?;
        let working = self.read_worktree(false, cache)?;
        let after = self.repo.find_tree(working.id)?;
        let index = self.index_tree()?;
        let mut changes = self.changes_between(before.as_ref(), &index, &after)?;
        if !changes.is_empty() {
            let ids = changes.iter().filter_map(|c| changes::owner(&c.path)).collect();
            let docs = self.change_documents([Some(&after), before.as_ref(), Some(&index)], ids);
            for change in &mut changes {
                change.document = changes::owner(&change.path).and_then(|id| docs.get(id).cloned());
                change.discard = DiscardPlan::new(change, &index, &after, &working)?.map(Into::into);
            }
        }
        let local_trees = Some(LocalTrees { index: index.id(), working: working.id });
        Ok((Status { branch: config.branch, remote: config.remote, head: head.map(|c| c.id().to_string()), changes, local_trees, ..Default::default() }, working))
    }

    fn validate_commit_assets(&self, files: &BTreeMap<String, Oid>, before: Option<&git2::Tree<'_>>) -> Result<()> {
        let previous = before.map(|tree| tree_files(&self.repo, tree)).transpose()?.unwrap_or_default();
        let removed_asset = previous.keys().any(|path| is_asset_path(path) && !files.contains_key(path));
        for (path, &oid) in files.iter().filter(|(path, _)| path.starts_with("Notes/")) {
            if previous.get(path) == Some(&oid) && !removed_asset { continue }
            let refs = self.note_assets(oid)?;
            let id = Path::new(path).file_stem().and_then(|name| name.to_str()).unwrap_or_default();
            for asset in refs {
                ensure!(crate::store::explicit_owner(&asset) == Some(id), "文章引用的库内资源不属于该文档：{path} → {asset}");
                ensure!(files.contains_key(&asset), "文章引用的库内资源缺失，请同时暂存相关资源：{path} → {asset}");
            }
        }
        Ok(())
    }

    fn note_assets(&self, oid: Oid) -> Result<BTreeSet<String>> {
        let blob = self.repo.find_blob(oid)?;
        let text = std::str::from_utf8(blob.content())?;
        let doc = crate::docxml::parse(text)?;
        let mut sources = doc.asset_sources_with_links(true, |link| {
            crate::markdown::percent_decode(link.split(['#', '?']).next().unwrap_or_default())
        });
        sources.extend(doc.cover.iter().map(|cover| cover.src.clone()));
        Ok(sources.into_iter().filter_map(|src| {
            let raw = Path::new(src.strip_prefix("file://").unwrap_or(&src));
            if let Ok(rel) = raw.strip_prefix(&self.root) { return crate::store::relative_asset_path(&rel.to_string_lossy()); }
            if let Some(asset) = crate::store::absolute_asset_suffix(&src) { return Some(asset); }
            crate::store::relative_asset_path(&src)
        }).collect())
    }

    fn changes_between(&self, before: Option<&git2::Tree<'_>>, index: &git2::Tree<'_>, after: &git2::Tree<'_>) -> Result<Vec<Change>> {
        let mut changes = BTreeMap::new();
        for (staged, from, to) in [(true, before, index), (false, Some(index), after)] {
            for delta in self.repo.diff_tree_to_tree(from, Some(to), None)?.deltas() {
                let path = delta.new_file().path().or_else(|| delta.old_file().path()).context("Git 变更缺少路径")?.to_string_lossy().into_owned();
                // After a local upgrade the old manifest still needs to be staged as a deletion.
                if !managed_path(&path) && !ManifestUpgrade::is_previous(&path) { continue }
                let blank_only = !is_asset_path(&path) && !is_xml_note(&path) && self.blank_line_delta(&delta)?;
                let change = changes.entry(path.clone()).or_insert(Change { path, document: None, kind: 'M', staged: false, unstaged: false, auto_restore: true, discard: None });
                change.auto_restore &= blank_only;
                change.kind = match delta.status() { git2::Delta::Added => 'A', git2::Delta::Deleted => 'D', _ => 'M' };
                if staged { change.staged = true; } else { change.unstaged = true; }
            }
        }
        if let Some(before) = before {
            for change in changes.values_mut().filter(|c| !c.auto_restore && is_xml_note(&c.path)) {
                let path = Path::new(&change.path);
                let (Ok(original), Ok(staged), Ok(current)) = (before.get_path(path), index.get_path(path), after.get_path(path)) else { continue };
                if [&original, &staged, &current].iter().any(|entry| entry.filemode() != 0o100644) { continue; }
                let original = self.repo.find_blob(original.id())?;
                // Keep a partially staged file visible if either version differs from HEAD.
                change.auto_restore = self.same_xml_blob(&original, staged.id())?
                    && (staged.id() == current.id() || self.same_xml_blob(&original, current.id())?);
            }
        }
        let mut managed = self.path_filter(before, index.get_name(MANIFEST).map(|e| e.id()));
        let mut result = Vec::with_capacity(changes.len());
        for change in changes.into_values() {
            if change.kind == 'D' && !managed(&change.path)? { continue }
            result.push(change);
        }
        Ok(result)
    }

    fn same_xml_blob(&self, original: &git2::Blob<'_>, id: Oid) -> Result<bool> {
        Ok(original.id() == id || crate::diff::same_xml_document(original.content(), self.repo.find_blob(id)?.content()))
    }

    fn blank_line_delta(&self, delta: &git2::DiffDelta<'_>) -> Result<bool> {
        let (old, new) = (delta.old_file(), delta.new_file());
        if delta.status() != git2::Delta::Modified
            || !matches!((old.mode(), new.mode()), (git2::FileMode::Blob, git2::FileMode::Blob)) { return Ok(false) }
        let old = self.repo.find_blob(old.id())?; let new = self.repo.find_blob(new.id())?;
        let (Ok(old), Ok(new)) = (std::str::from_utf8(old.content()), std::str::from_utf8(new.content())) else { return Ok(false) };
        if old.contains('\0') || new.contains('\0') { return Ok(false) }
        // Keep the exact bytes of nonblank lines, including their line endings.
        fn nonblank(text: &str) -> impl Iterator<Item = &str> {
            text.split_inclusive('\n').filter(|line| !crate::diff::is_blank_line(line))
        }
        Ok(nonblank(old).eq(nonblank(new)))
    }

    pub fn history(&self, document: Option<&str>, limit: usize) -> Result<Vec<Commit>> {
        self.history_while(document, limit, || true)
    }

    pub(super) fn history_while(&self, document: Option<&str>, limit: usize, current: impl Fn() -> bool) -> Result<Vec<Commit>> {
        if limit == 0 || !current() { return Ok(vec![]) }
        let mut walk = self.repo.revwalk()?;
        if walk.push_head().is_err() { return Ok(vec![]) }
        walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)?;
        let mut out = vec![];
        let mut history = document.map(|id| DocumentHistory { id, path: format!("{NOTES}/{id}.xml"),
            manifests: HashMap::new(), asset_paths: HashMap::new() });
        for id in walk {
            if !current() { break }
            let commit = self.repo.find_commit(id?)?;
            let tree = commit.tree()?;
            if let Some(history) = &mut history {
                let Some(key) = self.document_key(&tree, history)? else { continue };
                let previous = if let Ok(parent) = commit.parent(0) {
                    self.document_key(&parent.tree()?, history)?
                } else { None };
                if previous.as_ref() == Some(&key) { continue }
            } else if self.tree_manifest(&tree).is_err() { continue }
            out.push(Commit::from(&commit));
            if out.len() >= limit.min(200) { break }
        }
        Ok(out)
    }

    fn document_key(&self, tree: &git2::Tree<'_>, history: &mut DocumentHistory<'_>) -> Result<Option<DocumentKey>> {
        let Ok(entry) = tree.get_path(Path::new(&history.path)) else { return Ok(None) };
        let Some(manifest) = tree.get_name(MANIFEST) else { return Ok(None) };
        // A parent is usually the next commit in the walk. Validate each manifest once,
        // retaining just this UUID's metadata rather than a full index per revision.
        if history.manifests.len() >= 64 { history.manifests.clear(); }
        let metadata = history.manifests.entry(manifest.id()).or_insert_with(|| {
            let blob = self.repo.find_blob(manifest.id()).ok()?;
            let mut shared = Manifest::parse(blob.content()).ok()?;
            shared.notes.retain(|n| n.id == history.id);
            shared.trash.retain(|n| n.id == history.id);
            let meta = manifest_entries(shared).remove(&history.path)?;
            serde_json::to_string(&meta).ok()
        });
        let Some(metadata) = metadata else { return Ok(None) };
        let paths = match history.asset_paths.entry(entry.id()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(slot) => slot.insert(self.note_assets(entry.id())?),
        };
        let assets = paths.iter().map(|path| (path.clone(), tree.get_path(Path::new(path)).ok().map(|asset| asset.id()))).collect();
        Ok(Some(DocumentKey { body: entry.id(), metadata: metadata.clone(), assets }))
    }

    pub fn revision(&self, commit: &str, document: &str) -> Result<String> {
        let commit = self.repo.find_commit(Oid::from_str(commit)?)?;
        let tree = commit.tree()?;
        let entries = self.tree_manifest(&tree)?;
        let (path, _) = entries.iter().find(|(_, meta)| meta.id == document).context("这个提交中没有此文章")?;
        let oid = tree.get_path(Path::new(path))?.id();
        Ok(std::str::from_utf8(self.repo.find_blob(oid)?.content())?.to_string())
    }

    fn pointers(&self, history: Option<Oid>, tree: &git2::Tree<'_>) -> Result<Vec<Pointer>> {
        let mut pointers = BTreeMap::new();
        let mut trees = vec![tree.id()];
        if let Some(commit) = history {
            let mut walk = self.repo.revwalk()?; walk.push(commit)?;
            for id in walk { trees.push(self.repo.find_commit(id?)?.tree_id()); }
        }
        for tree in trees {
            let tree = self.repo.find_tree(tree)?;
            if self.tree_manifest(&tree).is_err() { continue }
            for (path, oid) in tree_files(&self.repo, &tree)? {
                if !is_asset_path(&path) { continue }
                let blob = self.repo.find_blob(oid)?;
                let p = Pointer::parse(blob.content())?.context("仓库中的图片未使用 LFS，已停止同步")?;
                pointers.insert(p.oid.clone(), p);
            }
        }
        Ok(pointers.into_values().collect())
    }

    pub fn push(&self, auth: &Auth) -> Result<()> {
        let config = self.config()?;
        validate_remote(&config.remote)?;
        let commit = self.repo.head()?.peel_to_commit()?;
        let head = commit.tree()?;
        let files = tree_files(&self.repo, &head)?;
        validate_tree(&self.repo, &files)?;
        let before = (commit.parent_count() != 0).then(|| commit.parent(0)?.tree()).transpose()?;
        self.validate_commit_assets(&files, before.as_ref())?;
        let pointers = self.pointers(Some(commit.id()), &head)?;
        lfs::Lfs::new(self.repo.path()).transfer(&config, &self.repo.config()?, &pointers, true, auth)?;
        let mut remote = self.remote(&config)?;
        let mut callbacks = callbacks(auth, &config);
        callbacks.push_update_reference(|_, status| status.map_or(Ok(()), |status| Err(git2::Error::from_str(status))));
        let mut options = git2::PushOptions::new(); options.remote_callbacks(callbacks);
        remote.push(&[&format!("{}:refs/heads/{}", commit.id(), config.branch)], Some(&mut options))?;
        Ok(())
    }

    /// Refresh the comparison without checking out notes or downloading LFS objects.
    pub fn fetch_status(&self, auth: &Auth) -> Result<()> { self.fetch_tracking(&self.config()?, auth) }

    fn fetch_tracking(&self, config: &Config, auth: &Auth) -> Result<()> {
        let Some(tracking) = self.tracking_ref(&config.remote, &config.branch)? else { return Ok(()) };
        validate_remote(&config.remote)?;
        let previous = self.upstream(&tracking)?;
        let target = self.download_branch(config, auth)?;
        self.update_tracking_after_fetch(config, &tracking, previous, target)
    }

    fn update_tracking_after_fetch(&self, config: &Config, tracking: &str, previous: Option<Oid>, target: Option<Oid>) -> Result<()> {
        if target == previous { return Ok(()) }
        let _lock = Store::lock(&self.root)?;
        ensure!(&self.config()? == config, "同步期间本地文档库发生变化，请重试");
        let mut tx = self.repo.transaction()?;
        tx.lock_ref(tracking)?;
        // Another fetch, push or pull may have updated this ref during the download.
        if self.upstream(tracking)? != previous { return Ok(()) }
        if let Some(id) = target {
            tx.set_target(tracking, id, None, "Otter: refresh Git status")?;
        } else { tx.remove(tracking)?; }
        tx.commit()?;
        Ok(())
    }

    pub fn refresh_commit_counts(&self, expected_remote: &str, auth: &Auth) -> Result<CommitCounts> {
        let config = self.config()?;
        ensure!(config.remote == expected_remote, "同步期间本地文档库发生变化，请重试");
        self.fetch_tracking(&config, auth)?;
        let Config { branch, remote, .. } = self.config()?;
        ensure!(remote == expected_remote, "同步期间本地文档库发生变化，请重试");
        let head = self.repo.head().ok().and_then(|h| h.peel_to_commit().ok()).map(|c| c.id());
        self.commit_counts(remote, branch, head)
    }

    fn tracking_ref(&self, remote: &str, branch: &str) -> Result<Option<String>> {
        let named = !remote.is_empty() && self.repo.config()?.get_string("remote.origin.url").is_ok_and(|url| url == remote);
        Ok((named && !self.repo.head_detached()?).then(|| format!("refs/remotes/origin/{branch}")))
    }

    /// Fast-forward only. Fetch/LFS failures never change current files or HEAD.
    pub fn pull(&self, auth: &Auth) -> Result<bool> { self.pull_with_log(auth, PULL_REFLOG) }

    fn pull_with_log(&self, auth: &Auth, reflog: &str) -> Result<bool> {
        let (config, target) = self.fetch_pull(auth)?;
        let Some(pull) = self.prepare_pull(config, target, None, auth)? else { return Ok(false) };
        match self.plan_drafts(pull)? {
            PullPlan::Apply(update) => { self.apply_update(&update, reflog)?; Ok(true) },
            PullPlan::Review(plan) => anyhow::bail!("同步冲突：{}", plan.conflicts()[0].title),
            PullPlan::Current => Ok(false),
        }
    }

    fn fetch_pull(&self, auth: &Auth) -> Result<(Config, git2::Commit<'_>)> {
        self.check_sync_branch()?;
        let previous = self.head_oid();
        if previous == Oid::ZERO_SHA1 {
            ensure!(self.bootstrap_worktree()?.is_some(), "本地文档库没有共同历史，请先备份本地文档");
        }
        let config = self.config()?; validate_remote(&config.remote)?;
        {
            let mut remote = self.remote(&config)?;
            let mut options = git2::FetchOptions::new(); options.remote_callbacks(callbacks(auth, &config));
            remote.fetch(&[&format!("refs/heads/{}:refs/remotes/origin/{}", config.branch, config.branch)], Some(&mut options), None)?;
        }
        let target = self.repo.find_reference(&format!("refs/remotes/origin/{}", config.branch))?.peel_to_commit()?;
        ensure!(self.config()? == config && self.head_oid() == previous, "同步期间本地文档库发生变化，请重试");
        Ok((config, target))
    }

    /// Download and validate objects without locking or changing the working tree.
    pub fn prepare_auto_pull(&self, auth: &Auth) -> Result<Option<PreparedPull>> {
        let config = self.config()?;
        if config.auto_pull_minutes == 0 || config.remote.is_empty() { return Ok(None) }
        self.check_sync_branch()?;
        validate_remote(&config.remote)?;
        let previous = self.head_oid();
        let trees = self.local_trees()?;
        if previous == Oid::ZERO_SHA1 && self.bootstrap_worktree()?.is_none() { return Ok(None) }
        let Some(target) = self.download_branch(&config, auth)? else { return Ok(None) };
        if self.config()? != config || self.head_oid() != previous { return Ok(None) }
        self.prepare_pull(config, self.repo.find_commit(target)?, Some(trees), auth)
    }

    fn download_branch(&self, config: &Config, auth: &Auth) -> Result<Option<Oid>> {
        let branch = format!("refs/heads/{}", config.branch);
        let mut remote = self.remote(config)?;
        let mut options = git2::FetchOptions::new(); options.remote_callbacks(callbacks(auth, config));
        // Read this connection's advertisement without racing other tracking-ref updates.
        remote.download(&[&branch], Some(&mut options))?;
        let oid = remote.list()?.iter().find(|head| head.name() == branch).map(|head| head.oid());
        remote.disconnect()?;
        Ok(oid)
    }

    fn head_oid(&self) -> Oid {
        self.repo.head().ok().and_then(|h| h.target()).unwrap_or(Oid::ZERO_SHA1)
    }

    fn prepare_pull(&self, config: Config, target: git2::Commit<'_>, local: Option<LocalTrees>, auth: &Auth) -> Result<Option<PreparedPull>> {
        let previous = self.head_oid();
        if previous == target.id() { return Ok(None) }
        if previous != Oid::ZERO_SHA1 {
            if self.repo.graph_descendant_of(previous, target.id())? { return Ok(None) }
            if !self.repo.graph_descendant_of(target.id(), previous)? { return Err(Diverged.into()) }
        }
        let tree = target.tree()?;
        let files = tree_files(&self.repo, &tree)?;
        validate_tree(&self.repo, &files)?;
        let before = (previous != Oid::ZERO_SHA1).then(|| self.repo.find_commit(previous)?.tree()).transpose()?;
        self.validate_commit_assets(&files, before.as_ref())?;
        self.download_assets(&config, auth, &target)?;
        // Manual pulls include edits saved during the transfer. Automatic pulls
        // keep their pre-download snapshot and skip a changed worktree.
        let local = match local { Some(trees) => trees, None => self.local_trees()? };
        Ok(Some(PreparedPull { root: self.root.clone(), config, previous, target: target.id(), local }))
    }

    fn download_assets(&self, config: &Config, auth: &Auth, target: &git2::Commit<'_>) -> Result<()> {
        let pointers = self.pointers(Some(target.id()), &target.tree()?)?;
        let lfs = lfs::Lfs::new(self.repo.path());
        lfs.transfer(config, &self.repo.config()?, &pointers, false, auth)
    }

    pub(crate) fn apply_auto_pull(&self, pull: PreparedPull) -> Result<bool> {
        if self.root != pull.root || self.config()? != pull.config || self.head_oid() != pull.previous { return Ok(false) }
        self.check_sync_branch()?;
        let working = self.read_worktree(false, None)?;
        if working.id != pull.local.working || self.index_tree()?.id() != pull.local.index { return Ok(false) }
        // Keep incoming changes visible even when the user needs to resolve a conflict.
        if let Ok(Some(tracking)) = self.tracking_ref(&pull.config.remote, &pull.config.branch) {
            let previous = self.repo.refname_to_id(&tracking).unwrap_or(Oid::ZERO_SHA1);
            // A manual refresh may have observed a newer tip during the download.
            if previous == Oid::ZERO_SHA1 || self.repo.graph_descendant_of(pull.target, previous).unwrap_or(false) {
                let _ = self.repo.reference_matching(&tracking, pull.target, true, previous, "Otter: automatic pull");
            }
        }
        if pull.previous == Oid::ZERO_SHA1 || (working.id == pull.local.index && self.repo.find_commit(pull.previous)?.tree_id() == working.id) {
            self.apply_pull(&pull, working, PULL_REFLOG)?;
            return Ok(true)
        }
        match self.plan_drafts(pull)? {
            PullPlan::Apply(update) => { self.apply_update(&update, PULL_REFLOG)?; Ok(true) },
            PullPlan::Review(_) => Err(DraftConflict::Working.into()),
            PullPlan::Current => Ok(false),
        }
    }

    fn apply_pull(&self, pull: &PreparedPull, working: Worktree, reflog: &str) -> Result<()> {
        let tree = self.repo.find_commit(pull.target)?.tree()?;
        self.apply_pull_trees(pull, working, &tree, &tree, reflog)
    }

    fn apply_pull_trees(&self, pull: &PreparedPull, working: Worktree, index: &git2::Tree<'_>, next: &git2::Tree<'_>, reflog: &str) -> Result<()> {
        let before = tree_files(&self.repo, &self.repo.find_tree(working.id)?)?;
        let after = tree_files(&self.repo, next)?;
        let mut updates = file_updates(&before, &after);
        updates.extend(working.placeholders.iter().filter_map(|path| after.get(path).map(|&oid| (path.as_str(), Some(oid)))));
        self.apply_updates(&updates, index, pull.target, &pull.config.branch, pull.previous, reflog)
    }

    fn bootstrap_worktree(&self) -> Result<Option<Worktree>> {
        let (status, working) = self.status_and_worktree(None)?;
        ensure!(status.head.is_none(), "同步期间本地文档库发生变化，请重试");
        self.library_index()?;
        // A fresh empty clone has only bootstrap metadata, not an initial commit.
        let shared = Manifest::parse(&std::fs::read(self.root.join(MANIFEST))?)?;
        let empty = shared.notes.is_empty() && shared.trash.is_empty();
        Ok((empty && !status.has_local_edits() && self.files()?.iter().all(|p| matches!(p.as_str(), MANIFEST | ".gitattributes" | ".gitignore"))).then_some(working))
    }

    pub fn revision_paths(&self, commit: &str) -> Result<BTreeMap<String, String>> {
        let tree = self.repo.find_commit(Oid::from_str(commit)?)?.tree()?;
        Ok(self.tree_manifest(&tree)?.into_iter().map(|(p, m)| (m.id, p)).collect())
    }

    pub fn revision_title(&self, commit: &str, document: &str) -> Result<Option<String>> {
        let tree = self.repo.find_commit(Oid::from_str(commit)?)?.tree()?;
        Ok(self.tree_manifest(&tree)?.values().find(|m| m.id == document).and_then(|m| m.extra.get("title")).and_then(|v| v.as_str()).map(str::to_string))
    }

    fn tree_manifest(&self, tree: &git2::Tree<'_>) -> Result<BTreeMap<String, Metadata>> {
        let entry = tree.get_name(MANIFEST).context("提交中缺少 metadata.json")?;
        Ok(manifest_entries(Manifest::parse(self.repo.find_blob(entry.id())?.content())?))
    }

    fn revision_asset_pointer(&self, commit: &str, source: &str) -> Result<Option<(String, Pointer)>> {
        let tree = self.repo.find_commit(Oid::from_str(commit)?)?.tree()?;
        let source = source.strip_prefix("file://").unwrap_or(source).replace('\\', "/");
        self.tree_manifest(&tree)?;
        let managed = |path: &str| is_asset_path(path).then(|| path.to_string());
        let relative = |source: &str| {
            if source.starts_with('/') || source.as_bytes().get(1) == Some(&b':') {
                let root = self.root.to_string_lossy().replace('\\', "/");
                source.strip_prefix(&root).and_then(|rest| rest.strip_prefix('/')).and_then(managed)
                    .or_else(|| source.match_indices('/').filter_map(|(i, _)| managed(&source[i + 1..]))
                        .find(|path| tree.get_path(Path::new(path)).is_ok()))
            } else { crate::store::relative_asset_path(source) }
        };
        let direct = relative(&source);
        let relative = if direct.as_ref().is_some_and(|path| tree.get_path(Path::new(path)).is_ok()) { direct }
            else { relative(&crate::markdown::percent_decode(source.split(['#', '?']).next().unwrap_or_default())).or(direct) };
        let Some(path) = relative else { return Ok(None) };
        let entry = tree.get_path(Path::new(&path))?;
        ensure!(entry.filemode() == 0o100644, "历史资源不是普通文件");
        let blob = self.repo.find_blob(entry.id())?;
        let pointer = Pointer::parse(blob.content())?.context("历史资源未使用 LFS")?;
        Ok(Some((path, pointer)))
    }

    pub(super) fn revision_drawing_asset(&self, commit: &str, source: &str) -> Result<Option<String>> {
        Ok(self.revision_asset_pointer(commit, source)?.map(|(_, p)| p.drawing_source()))
    }

    pub(super) fn read_drawing_asset(&self, oid: &str, size: &str, limit: u64) -> Result<Vec<u8>> {
        let pointer = Pointer::from_parts(oid, size.parse().context("无效的 LFS 文件大小")?)?;
        lfs::Lfs::new(self.repo.path()).read_bounded(&pointer, limit)
    }

    /// A cache path prevents old assets from replacing current files.
    pub(super) fn revision_asset(&self, commit: &str, source: &str) -> Result<Option<String>> {
        let Some((path, pointer)) = self.revision_asset_pointer(commit, source)? else { return Ok(None) };
        Ok(Some(self.preview_asset(&path, &pointer)?))
    }

    fn preview_asset(&self, path: &str, pointer: &Pointer) -> Result<String> {
        let dir = path.split_once('/').context("历史资源目录缺失")?.0;
        let name = path.rsplit('/').next().context("历史资源缺少文件名")?;
        let destination = format!(".otter/git-preview/{dir}/{}/{name}", pointer.oid);
        let target = safe_path(&self.root, &destination)?;
        lfs::Lfs::new(self.repo.path()).materialize(pointer, &target)?;
        Ok(destination)
    }

    fn apply_updates(&self, updates: &BTreeMap<&str, Option<Oid>>, tree: &git2::Tree<'_>, target: Oid, branch: &str, previous: Oid, reflog: &str) -> Result<()> {
        let reference = format!("refs/heads/{branch}");
        let index_path = self.repo.path().join("index");
        let old_index = match std::fs::read(&index_path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let current = self.files()?;
        let backup = self.repo.path().join(format!("otter-apply-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&backup)?;
        let mut existed = BTreeSet::new();
        let mut written = Vec::new();
        let mut index_written = false;
        let lfs = lfs::Lfs::new(self.repo.path());
        let result = (|| -> Result<()> {
            for &path in updates.keys() {
                let file = safe_path(&self.root, path)?;
                if file.exists() {
                    ensure!(current.contains(path), "远端文件与未跟踪文件同名：{path}");
                    let copy = backup.join(path); std::fs::create_dir_all(copy.parent().unwrap())?;
                    std::fs::copy(file, copy)?; existed.insert(path);
                }
            }
            for (&path, oid) in updates {
                let file = safe_path(&self.root, path)?;
                if let Some(oid) = oid {
                    let blob = self.repo.find_blob(*oid)?;
                    std::fs::create_dir_all(file.parent().unwrap())?;
                    crate::store::write_atomic_with(&file, |file| {
                        use std::io::Write;
                        if is_asset_path(path) { lfs.copy_to(&Pointer::parse(blob.content())?.context("图片缺少 LFS 指针")?, file) }
                        else { Ok(file.write_all(blob.content())?) }
                    }, || {
                        ensure!(existed.contains(path) || !file.exists(), "远端文件与未跟踪文件同名：{path}");
                        // A directory fsync can fail after the new file is already in place.
                        written.push(path);
                        Ok(())
                    })?;
                } else if existed.contains(path) { std::fs::remove_file(file)?; written.push(path); }
            }
            let mut index = self.repo.index()?; index.read_tree(tree)?; index.write()?;
            index_written = true;
            self.repo.reference_matching(&reference, target, true, previous, reflog)?;
            Ok(())
        })();
        if let Err(error) = result {
            let mut rollback = true;
            for path in written.into_iter().rev() {
                let file = self.root.join(path);
                if existed.contains(path) { rollback &= std::fs::copy(backup.join(path), file).is_ok(); }
                else if file.exists() { rollback &= std::fs::remove_file(file).is_ok(); }
            }
            if index_written {
                match &old_index {
                    Some(bytes) => rollback &= crate::store::write_atomic(&index_path, bytes).is_ok(),
                    None if index_path.exists() => rollback &= std::fs::remove_file(&index_path).is_ok(),
                    _ => {},
                }
            }
            if rollback { let _ = std::fs::remove_dir_all(&backup); return Err(error); }
            return Err(error.context(format!("同步应用失败，恢复备份位置：{}", backup.display())));
        }
        let _ = std::fs::remove_dir_all(backup);
        Ok(())
    }
}

fn file_updates<'a>(before: &'a BTreeMap<String, Oid>, after: &'a BTreeMap<String, Oid>) -> BTreeMap<&'a str, Option<Oid>> {
    let mut updates: BTreeMap<_, _> = after.iter().filter(|(path, oid)| before.get(*path) != Some(*oid))
        .map(|(path, oid)| (path.as_str(), Some(*oid))).collect();
    updates.extend(before.keys().filter(|path| !after.contains_key(*path)).map(|path| (path.as_str(), None)));
    updates
}

fn callbacks<'a>(auth: &'a Auth, config: &'a Config) -> git2::RemoteCallbacks<'a> {
    let mut callbacks = git2::RemoteCallbacks::new();
    let key = transport::ssh_key(&config.ssh_key);
    let ssh = transport::SshRemote::parse(&config.remote).ok().flatten();
    let ssh_username = ssh.as_ref().map(|s| s.username.clone());
    callbacks.certificate_check(move |cert, host| {
        if let Some(ssh) = &ssh && let Some(cert) = cert.as_hostkey() {
            let session = ssh2::Session::new().map_err(|e| git2::Error::from_str(&e.to_string()))?;
            let key = cert.hostkey().ok_or_else(|| git2::Error::from_str("SSH 服务器未提供主机密钥"))?;
            transport::check_host(&session, host, ssh.port, key).map_err(|e| git2::Error::from_str(&e.to_string()))?;
            return Ok(git2::CertificateCheckStatus::CertificateOk);
        }
        Ok(git2::CertificateCheckStatus::CertificatePassthrough)
    });
    let mut attempts = 0;
    callbacks.credentials(move |_, username, allowed| {
        let username = username.or(ssh_username.as_deref()).unwrap_or(&auth.username);
        if allowed.contains(git2::CredentialType::USERNAME) { return git2::Cred::username(username) }
        attempts += 1;
        if attempts > 3 { return Err(git2::Error::from_str("Git 认证失败，请检查令牌或 SSH 私钥")) }
        if allowed.contains(git2::CredentialType::SSH_KEY) {
            return match &key {
                Some(key) => git2::Cred::ssh_key(username, None, key, (!auth.ssh_passphrase.is_empty()).then_some(auth.ssh_passphrase.as_str())),
                None => git2::Cred::ssh_key_from_agent(username),
            };
        }
        if !auth.token.is_empty() && allowed.contains(git2::CredentialType::USER_PASS_PLAINTEXT) {
            return git2::Cred::userpass_plaintext(username, &auth.token);
        }
        Err(git2::Error::from_str("Git 认证失败，请提供访问令牌或 SSH 私钥"))
    });
    callbacks.push_update_reference(|_, status| match status { Some(error) => Err(git2::Error::from_str(error)), None => Ok(()) });
    callbacks
}

fn local_remote(remote: &str) -> Option<PathBuf> {
    if remote.starts_with("file://") { return url::Url::parse(remote).ok()?.to_file_path().ok() }
    Path::new(remote).is_absolute().then(|| PathBuf::from(remote))
}

fn validate_remote(remote: &str) -> Result<()> {
    ensure!(!remote.is_empty(), "请先配置远端仓库地址");
    if local_remote(remote).is_some() { return Ok(()) }
    if transport::SshRemote::parse(remote)?.is_some() { return Ok(()) }
    http_url(remote)
}

fn http_url(text: &str) -> Result<()> {
    let url = url::Url::parse(text).context("无效的服务器地址")?;
    ensure!(url.username().is_empty() && url.password().is_none(), "地址中不能包含密码或令牌，请使用认证字段");
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    ensure!(url.scheme() == "https" || (url.scheme() == "http" && loopback), "请使用 HTTPS 仓库；本地测试可使用回环 HTTP 或本地仓库路径");
    Ok(())
}

/// Only normal components, with no symlink in any existing part of the path.
pub(crate) fn safe_path(root: &Path, path: &str) -> Result<PathBuf> {
    ensure!(!path.is_empty() && !path.contains('\\') && Path::new(path).components().all(|c| matches!(c, Component::Normal(_))), "无效的文档库路径");
    let mut out = root.to_path_buf();
    for part in path.split('/') {
        out.push(part);
        match out.symlink_metadata() {
            Ok(meta) => ensure!(!meta.file_type().is_symlink(), "文档库文件不能使用符号链接：{path}"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
            Err(e) => return Err(e.into()),
        }
    }
    Ok(out)
}

#[derive(Serialize)]
struct Metadata { id: String, extra: BTreeMap<String, serde_json::Value> }

#[derive(PartialEq, Eq)]
struct DocumentKey { body: Oid, metadata: String, assets: BTreeMap<String, Option<Oid>> }

struct DocumentHistory<'a> {
    id: &'a str, path: String, manifests: HashMap<Oid, Option<String>>, asset_paths: HashMap<Oid, BTreeSet<String>>,
}

fn manifest(bytes: &[u8]) -> Result<BTreeMap<String, Metadata>> {
    Ok(manifest_entries(Manifest::parse(bytes)?))
}

fn manifest_entries(shared: Manifest) -> BTreeMap<String, Metadata> {
    let mut entries = BTreeMap::new();
    for note in shared.notes {
        let mut extra = note.extra; extra.insert("title".into(), note.title.into());
        extra.insert("parentId".into(), note.parent.into());
        entries.insert(format!("{NOTES}/{}", note.filename), Metadata { id: note.id, extra });
    }
    for deleted in shared.trash {
        let path = deleted.body_rel();
        let mut extra = deleted.extra; extra.insert("title".into(), deleted.title.into());
        entries.insert(path, Metadata { id: deleted.id, extra });
    }
    entries
}

fn managed_asset_name(name: &str) -> bool { !name.is_empty() && !name.starts_with('.') }

fn collect(root: &Path, dir: &str, out: &mut BTreeSet<String>) -> Result<()> {
    let dir_path = safe_path(root, dir)?;
    if !dir_path.exists() { return Ok(()) }
    for entry in std::fs::read_dir(dir_path)? {
        let entry = entry?;
        let name = entry.file_name().into_string().map_err(|_| anyhow::anyhow!("资源文件名不是 UTF-8"))?;
        if !managed_asset_name(&name) { continue }
        let path = format!("{dir}/{name}");
        ensure!(!entry.file_type()?.is_symlink(), "资源不能使用符号链接：{path}");
        if entry.file_type()?.is_dir() { collect(root, &path, out)?; } else { out.insert(path); }
    }
    Ok(())
}

fn tree_files(repo: &Repository, tree: &git2::Tree<'_>) -> Result<BTreeMap<String, Oid>> {
    fn visit(repo: &Repository, tree: &git2::Tree<'_>, prefix: &str, out: &mut BTreeMap<String, Oid>) -> Result<()> {
        for entry in tree {
            let name = entry.name().context("Git 路径不是 UTF-8")?;
            let path = format!("{prefix}{name}");
            if entry.kind() == Some(git2::ObjectType::Tree) { visit(repo, &repo.find_tree(entry.id())?, &format!("{path}/"), out)?; }
            else {
                ensure!(entry.kind() == Some(git2::ObjectType::Blob) && entry.filemode() == 0o100644, "Git 文档库不允许符号链接或可执行文件");
                out.insert(path, entry.id());
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new(); visit(repo, tree, "", &mut out)?; Ok(out)
}

fn validate_tree(repo: &Repository, files: &BTreeMap<String, Oid>) -> Result<()> {
    let bytes = repo.find_blob(*files.get(MANIFEST).context("远端缺少 metadata.json")?)?;
    let shared = Manifest::parse(bytes.content())
        .context("远端文档库格式不兼容")?;
    let entries = manifest_entries(shared);
    for path in files.keys() {
        let allowed = matches!(path.as_str(), MANIFEST | ".gitattributes" | ".gitignore")
            || entries.contains_key(path) || is_asset_path(path);
        ensure!(allowed && !path.split('/').any(|p| p == ".." || p.eq_ignore_ascii_case(".git")), "远端包含不属于文档库的路径：{path}");
    }
    for path in entries.keys() {
        let oid = files.get(path).with_context(|| format!("远端缺少文章：{path}"))?;
        let blob = repo.find_blob(*oid)?;
        ensure!(blob.size() as u64 <= crate::store::EXPORT_FILE_LIMIT, "远端文章过大");
        let text = std::str::from_utf8(blob.content()).context("远端文章不是 UTF-8")?;
        crate::docxml::parse(text).context("远端 DocxXML 文章无效")?;
    }
    Ok(())
}
