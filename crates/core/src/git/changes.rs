//! Read-only comparisons against the same managed tree used by commits.
use super::*;
use std::sync::Arc;
use crate::{diff::{self, DiffChange}, model::{Block, BlockKind}, store::IMAGE};

pub(super) fn owner(path: &str) -> Option<&str> {
    let (dir, file) = path.split_once('/')?;
    if dir == NOTES { return file.rsplit_once('.').map(|(id, _)| id) }
    crate::store::explicit_owner(path)
}

#[derive(Clone, Debug)]
pub struct ChangeDocument {
    pub id: String,
    pub title: String,
    pub parents: Vec<String>,
}

pub struct ChangePreview {
    pub from_index: bool,
    pub title: String,
    pub lines: Vec<DiffChange<String>>,
    pub source: Option<SourceDiff>,
    pub formatted: Option<diff::FormattedDiff>,
    pub binary: bool,
    /// Baseline and target. A missing side was added or deleted.
    pub drawing: Option<[Option<String>; 2]>,
}

impl ChangePreview {
    fn new(title: String, from_index: bool) -> Self {
        Self { from_index, title, lines: vec![], source: None, formatted: None, binary: true, drawing: None }
    }
}

/// Keep the exact inputs of the formatted comparison until the user asks for XML.
pub struct SourceDiff { old: String, new: String }

impl SourceDiff {
    pub fn lines(&self) -> Result<Vec<DiffChange<String>>> {
        let lines = diff::git_lines(&self.old, &self.new, false)?;
        if lines.is_empty() && self.old != self.new && !diff::same_xml_document(self.old.as_bytes(), self.new.as_bytes()) {
            return diff::git_lines(&self.old, &self.new, true);
        }
        Ok(lines)
    }
}

pub(super) fn managed_asset(path: &str) -> bool {
    is_asset_path(path) && path.split('/').skip(1).all(managed_asset_name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommitRange {
    before: Option<Oid>, pub(super) after: Oid, pub commits: usize, pub pulled: bool,
}

#[derive(Clone, Debug)]
pub struct RemoteDiff { pub range: CommitRange, pub changes: Vec<Change> }

pub struct HistoryEntry { pub commit: Commit, pub range: CommitRange, pub changes: Vec<Change> }
pub struct HistoryPage { pub entries: Vec<HistoryEntry>, pub next: Option<usize> }

pub enum RevisionFile {
    Text { source: String, document: Option<crate::model::Document> },
    Image(PathBuf), Drawing(String), Attachment(PathBuf),
}

impl CommitRange {
    pub fn parent_id(&self) -> Option<String> { self.before.map(|id| id.to_string()) }
}

impl LibraryRepo {
    /// Reading a commit does not require a clean or even readable worktree.
    pub fn history_tip(&self) -> Result<Option<String>> {
        match self.repo.head() {
            Ok(head) => Ok(Some(head.peel_to_commit()?.id().to_string())),
            Err(e) if e.code() == git2::ErrorCode::UnbornBranch => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Offset is in the walk from a fixed tip, including skipped format versions.
    /// A merge is compared with its first parent, but the walk visits both sides.
    pub fn history_page(&self, tip: &str, offset: usize, limit: usize, current: impl Fn() -> bool) -> Result<HistoryPage> {
        ensure!(limit > 0, "无效的分页大小");
        let mut walk = self.repo.revwalk()?;
        walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)?;
        walk.push(Oid::from_str(tip)?)?;
        let mut page = HistoryPage { entries: vec![], next: None };
        let mut manifests = HashMap::new();
        let mut supported = |tree: &git2::Tree<'_>| -> Result<bool> {
            let Some(entry) = tree.get_name(MANIFEST) else { return Ok(false) };
            if let Some(valid) = manifests.get(&entry.id()) { return Ok(*valid) }
            let valid = Manifest::parse(self.repo.find_blob(entry.id())?.content()).is_ok();
            manifests.insert(entry.id(), valid);
            Ok(valid)
        };
        for (index, id) in walk.enumerate() {
            ensure!(current(), "已取消预览");
            let id = id?;
            if index < offset { continue }
            let commit = self.repo.find_commit(id)?;
            let after = commit.tree()?;
            if !supported(&after)? { continue }
            if page.entries.len() == limit { page.next = Some(index); break }
            let mut before = None;
            if commit.parent_count() > 0 {
                let parent = commit.parent(0)?;
                if supported(&parent.tree()?)? { before = Some(parent.id()); }
            }
            let range = CommitRange { before, after: id, commits: 1, pulled: false };
            page.entries.push(HistoryEntry { commit: Commit::from(&commit), range, changes: self.range_changes(range)? });
        }
        Ok(page)
    }

    pub(super) fn remote_diff(&self, branch: &str, head: Option<Oid>, upstream: Option<Oid>, ahead: usize, behind: usize) -> Result<Option<RemoteDiff>> {
        let range = if behind > 0 {
            let after = upstream.context("缺少远端提交")?;
            // Exclude local-only edits even when a fast-forward isn't possible.
            let before = match head {
                Some(id) if ahead > 0 => Some(self.repo.merge_base(id, after)?),
                _ => head,
            };
            CommitRange { before, after, commits: behind, pulled: false }
        } else {
            let Some(head) = head else { return Ok(None) };
            let log = self.repo.reflog(&format!("refs/heads/{branch}"))?;
            let Some(entry) = log.iter().find(|e| e.message().ok().flatten() == Some(PULL_REFLOG)) else { return Ok(None) };
            let (before, after) = (entry.id_old(), entry.id_new());
            if head != after && !self.repo.graph_descendant_of(head, after)? { return Ok(None) }
            let before = (before != Oid::ZERO_SHA1).then_some(before);
            let commits = if let Some(id) = before { self.repo.graph_ahead_behind(after, id)?.0 } else { self.commit_count(after)? };
            CommitRange { before, after, commits, pulled: true }
        };
        Ok(Some(RemoteDiff { range, changes: self.range_changes(range)? }))
    }

    fn range_changes(&self, range: CommitRange) -> Result<Vec<Change>> {
        let (before, after) = self.range_trees(range)?;
        let diff = self.repo.diff_tree_to_tree(before.as_ref(), Some(&after), None)?;
        let mut changes = Vec::new();
        for delta in diff.deltas() {
            let path = delta.new_file().path().or_else(|| delta.old_file().path()).context("Git 变更缺少路径")?.to_string_lossy().into_owned();
            let kind = match delta.status() { git2::Delta::Added => 'A', git2::Delta::Deleted => 'D', _ => 'M' };
            changes.push(Change { path, document: None, kind, staged: false, unstaged: false, auto_restore: false, discard: None });
        }
        let ids = changes.iter().filter_map(|c| owner(&c.path)).collect();
        let docs = self.change_documents([Some(&after), before.as_ref()], ids);
        for change in &mut changes { change.document = owner(&change.path).and_then(|id| docs.get(id).cloned()); }
        Ok(changes)
    }

    fn range_trees(&self, range: CommitRange) -> Result<(Option<git2::Tree<'_>>, git2::Tree<'_>)> {
        let before = range.before.map(|id| self.repo.find_commit(id)?.tree()).transpose()?;
        Ok((before, self.repo.find_commit(range.after)?.tree()?))
    }

    pub fn range_preview_while(&self, range: CommitRange, path: &str, current: impl Fn() -> bool) -> Result<ChangePreview> {
        ensure!(current(), "已取消预览");
        let (before, after) = self.range_trees(range)?;
        let old = before.as_ref().and_then(|t| t.get_path(Path::new(path)).ok());
        let new = after.get_path(Path::new(path)).ok();
        ensure!(old.is_some() || new.is_some(), "这个文件不在 Git 管理的文档库中");
        let mut preview = ChangePreview::new(path.to_string(), false);
        if is_asset_path(path) {
            if path.split_once('/').is_some_and(|(dir, _)| dir == DRAWING) && path.ends_with(".excalidraw") {
                preview.drawing = Some([before.as_ref(), Some(&after)].map(|t| t.and_then(|t| self.asset_pointer(t, path)).map(|p| p.drawing_source())));
            }
            return Ok(preview)
        }
        self.compare_contents(preview, path, [before.as_ref(), Some(&after)], [self.preview_bytes(old)?, self.preview_bytes(new)?], current)
    }

    fn preview_bytes(&self, entry: Option<git2::TreeEntry<'_>>) -> Result<Vec<u8>> {
        let Some(entry) = entry else { return Ok(vec![]) };
        let blob = self.repo.find_blob(entry.id())?;
        ensure!(blob.size() <= crate::store::EXPORT_FILE_LIMIT as usize, "文件过大，无法对比");
        Ok(blob.content().to_vec())
    }

    /// Open the complete file, including unchanged blocks. A deletion belongs to
    /// the parent tree. Never resolve missing historical assets in the worktree.
    pub fn revision_file(&self, range: CommitRange, path: &str, current: impl Fn() -> bool) -> Result<RevisionFile> {
        ensure!(current(), "已取消预览");
        let (before, after) = self.range_trees(range)?;
        let (tree, entry) = match after.get_path(Path::new(path)) {
            Ok(entry) => (&after, entry),
            Err(e) if e.code() == git2::ErrorCode::NotFound => {
                let tree = before.as_ref().context("这个提交中没有此文件")?;
                (tree, tree.get_path(Path::new(path))?)
            },
            Err(e) => return Err(e.into()),
        };
        ensure!(entry.filemode() == 0o100644, "历史文件不是普通文件");
        if let Some((dir, _)) = path.split_once('/') && RESOURCE_DIRS.contains(&dir) {
            let pointer = self.asset_pointer(tree, path).context("历史资源未使用 LFS")?;
            if dir == DRAWING && path.ends_with(".excalidraw") {
                return Ok(RevisionFile::Drawing(pointer.drawing_source()))
            }
            let file = self.root.join(self.preview_asset(path, &pointer)?);
            return Ok(if dir == IMAGE { RevisionFile::Image(file) } else { RevisionFile::Attachment(file) })
        }
        let source = String::from_utf8(self.preview_bytes(Some(entry))?)?;
        let mut document = is_xml_note(path).then(|| crate::docxml::parse(&source).ok()).flatten();
        if let Some(doc) = &mut document {
            if let Some(id) = owner(path) && let Some(meta) = self.change_documents([Some(tree)], BTreeSet::from([id])).get(id) {
                doc.title = crate::model::RichText::plain(&meta.title);
            }
            diff::number_lists(&mut doc.blocks);
            for block in &mut doc.blocks {
                ensure!(current(), "已取消预览");
                preview_sources(block, &mut |src, image| {
                    *src = self.asset_pointer(tree, src).map(|p| if image {
                        self.preview_asset(src, &p).unwrap_or_default()
                    } else { p.drawing_source() }).unwrap_or_default();
                    Ok(())
                })?;
            }
        }
        Ok(RevisionFile::Text { source, document })
    }

    // Resolve the whole breadcrumb in the manifest that supplied the title.
    // A deleted document's parents may have moved or disappeared since then.
    pub(super) fn change_documents<'a>(&self, trees: impl IntoIterator<Item = Option<&'a git2::Tree<'a>>>, mut ids: BTreeSet<&str>) -> BTreeMap<String, Arc<ChangeDocument>> {
        let mut docs = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for tree in trees.into_iter().flatten() {
            if ids.is_empty() { break }
            let Some(entry) = tree.get_name(MANIFEST) else { continue };
            if !seen.insert(entry.id()) { continue }
            let Ok(blob) = self.repo.find_blob(entry.id()) else { continue };
            let Ok(manifest) = Manifest::parse(blob.content()) else { continue };
            let notes: BTreeMap<_, _> = manifest.notes.iter().map(|n| (&n.id, (&n.title, n.parent.as_ref())))
                .chain(manifest.trash.iter().map(|n| (&n.id, (&n.title, n.parent.as_ref())))).collect();
            for (&id, &(title, mut parent)) in &notes {
                if !ids.remove(id.as_str()) { continue }
                let mut parents = vec![];
                let mut visited = BTreeSet::from([id]);
                while let Some(p) = parent && visited.insert(p) && let Some(&(name, next)) = notes.get(p) {
                    parents.push(name.clone());
                    parent = next;
                }
                parents.reverse();
                docs.insert(id.clone(), Arc::new(ChangeDocument { id: id.clone(), title: title.clone(), parents }));
            }
        }
        docs
    }

    fn asset_pointer(&self, tree: &git2::Tree<'_>, path: &str) -> Option<Pointer> {
        if !is_asset_path(path) { return None }
        let entry = tree.get_path(Path::new(path)).ok()?;
        let blob = self.repo.find_blob(entry.id()).ok()?;
        Pointer::parse(blob.content()).ok().flatten()
    }

    fn working_asset(&self, source: &str, image: bool) -> Result<Option<(Pointer, String)>> {
        if !managed_asset(source) { return Ok(None) }
        let file = safe_path(&self.root, source)?;
        if !file.try_exists()? { return Ok(None) }
        let (pointer, placeholder) = Pointer::inspect(&mut std::fs::File::open(file)?)?;
        let uri = if !placeholder { source.to_string() }
            else if image { self.preview_asset(source, &pointer).unwrap_or_default() }
            else { pointer.drawing_source() };
        Ok(Some((pointer, uri)))
    }

    pub fn change_preview(&self, path: &str) -> Result<ChangePreview> {
        self.change_preview_while(path, || true)
    }

    /// Stop between expensive steps when the selection changes.
    pub fn change_preview_while(&self, path: &str, current: impl Fn() -> bool) -> Result<ChangePreview> {
        ensure!(current(), "已取消预览");
        ensure!(managed_path(path) || ManifestUpgrade::is_previous(path), "这个文件不在 Git 管理的文档库中");
        let file = safe_path(&self.root, path)?;
        let head = self.repo.head().ok().and_then(|h| h.peel_to_tree().ok());
        // Membership and titles come from the manifest. Never build a Git tree or
        // read unrelated bodies and LFS objects just to display one change.
        let bytes = crate::store::read_bounded(&safe_path(&self.root, MANIFEST)?, crate::manifest::MAX_BYTES as u64)?;
        let manifest = Manifest::parse(&bytes)?;
        let note = owner(path).and_then(|id| manifest.notes.iter().map(|n| (&n.id, &n.filename, &n.title))
            .chain(manifest.trash.iter().map(|n| (&n.id, &n.filename, &n.title))).find(|(key, _, _)| key.as_str() == id));
        let managed = path == MANIFEST || RULE_FILES.contains(&path) || managed_asset(path)
            || note.is_some_and(|(_, filename, _)| path.split_once('/') == Some((NOTES, filename.as_str())));
        ensure!(managed || !file.try_exists()?, "这个文件不在 Git 管理的文档库中");
        let exists = managed && file.try_exists()? && file.is_file();
        // A staged addition can be permanently deleted before its first commit.
        let from_index = !exists && head.as_ref().is_none_or(|t| t.get_path(Path::new(path)).is_err());
        let before = if from_index { Some(self.index_tree()?) } else { head };
        let old = before.as_ref().and_then(|t| t.get_path(Path::new(path)).ok());
        ensure!(old.is_some() || exists, "这个文件不在 Git 管理的文档库中");
        if !managed && is_xml_note(path) {
            ensure!(before.as_ref().is_some_and(|tree| self.tree_manifest(tree).is_ok_and(|m| m.contains_key(path))),
                "这个文件不在 Git 管理的文档库中");
        }
        let title = note.map(|(_, _, title)| title.clone()).or_else(|| {
            let id = owner(path)?;
            self.change_documents([before.as_ref()], BTreeSet::from([id])).get(id).map(|doc| doc.title.clone())
        }).unwrap_or_else(|| path.to_string());
        let mut preview = ChangePreview::new(title, from_index);
        if is_asset_path(path) {
            if path.split_once('/').is_some_and(|(dir, _)| dir == DRAWING) && path.ends_with(".excalidraw") {
                let previous = old.map(|entry| -> Result<String> {
                    let blob = self.repo.find_blob(entry.id())?;
                    Ok(Pointer::parse(blob.content())?.context("画板缺少 LFS 指针")?.drawing_source())
                }).transpose()?;
                let current = if exists {
                    Some(Pointer::placeholder(&file)?.map_or_else(|| path.to_string(), |p| p.drawing_source()))
                } else { None };
                preview.drawing = Some([previous, current]);
            }
            return Ok(preview)
        }
        let old = self.preview_bytes(old)?;
        let new = if path == MANIFEST { bytes } else if exists {
            crate::store::read_bounded(&file, crate::store::EXPORT_FILE_LIMIT)?
        } else { vec![] };
        self.compare_contents(preview, path, [before.as_ref(), None], [old, new], current)
    }

    fn compare_contents(&self, mut preview: ChangePreview, path: &str, [before, after]: [Option<&git2::Tree<'_>>; 2],
        [old, new]: [Vec<u8>; 2], current: impl Fn() -> bool) -> Result<ChangePreview> {
        ensure!(current(), "已取消预览");
        if old.contains(&0) || new.contains(&0) { return Ok(preview) }
        let (Ok(old), Ok(new)) = (String::from_utf8(old), String::from_utf8(new)) else { return Ok(preview) };
        preview.binary = false;
        if path.ends_with(".xml") {
            let mut assets = BTreeMap::new();
            preview.formatted = diff::formatted_with(&old, &new, |previous, block, key| {
                ensure!(current(), "已取消预览");
                preview_sources(block, &mut |source, image| {
                    if image && after.is_none() && !managed_asset(source) { return Ok(()) }
                    use std::collections::btree_map::Entry;
                    // A save can change only the scene, leaving even the dimensions unchanged.
                    let (oid, resolved) = match assets.entry((previous, image, source.clone())) {
                        Entry::Occupied(e) => e.into_mut(),
                        Entry::Vacant(e) => {
                            let asset = if previous || after.is_some() {
                                let tree = if previous { before } else { after };
                                tree.and_then(|t| self.asset_pointer(t, source)).map(|p| {
                                    // Never fall back to a working file for an incoming image.
                                    let uri = if image { self.preview_asset(source, &p).unwrap_or_default() } else { p.drawing_source() };
                                    (p.oid, uri)
                                })
                            } else {
                                self.working_asset(source, image)?.map(|(p, uri)| (p.oid, uri))
                            };
                            e.insert(asset.unwrap_or_default())
                        }
                    };
                    key.push('\0'); key.push_str(oid);
                    source.clone_from(resolved);
                    Ok(())
                })
            })?;
            if preview.formatted.is_none() {
                preview.lines = diff::git_lines(&diff::readable(&old), &diff::readable(&new), true)?;
            }
            preview.source = Some(SourceDiff { old, new });
        } else {
            preview.lines = diff::git_lines(&old, &new, false)?;
        }
        ensure!(current(), "已取消预览");
        Ok(preview)
    }
}

pub(super) fn preview_sources(block: &mut Block, f: &mut impl FnMut(&mut String, bool) -> Result<()>) -> Result<()> {
    match &mut block.kind {
        BlockKind::Image { src, .. } => f(src, true)?,
        BlockKind::Drawing(d) => {
            f(&mut d.source, false)?;
            if !d.preview.is_empty() { f(&mut d.preview, false)?; }
        }
        BlockKind::Table(t) => for cell in t.rows.iter_mut().flatten() {
            for child in &mut cell.blocks { preview_sources(child, f)?; }
        },
        _ => {}
    }
    for child in &mut block.children { preview_sources(child, f)?; }
    Ok(())
}
