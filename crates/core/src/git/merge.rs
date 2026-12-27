//! Plan against immutable Git trees. Only the final confirmed tree enters the worktree.
use super::*;
use super::sync::merge_value;
use crate::{docxml, manifest::{Deleted, Note}, model::{Block, BlockKind, Document, RichText}, store::{FILES, IMAGE}};
use std::sync::Arc;

mod body;

// Keeping a live document can split one deletion into several disconnected
// subtrees. Only follow parent links within the original deletion group.
fn regroup_trash(trash: &mut [Deleted]) {
    let ids: HashMap<_, _> = trash.iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect();
    let mut children = vec![vec![]; trash.len()];
    let mut roots = vec![];
    for (i, t) in trash.iter().enumerate() {
        if let Some(group) = &t.root && let Some(&p) = t.parent.as_deref().and_then(|id| ids.get(id))
            && trash[p].root.as_ref().unwrap_or(&trash[p].id) == group {
            children[p].push(i);
        } else { roots.push(i); }
    }
    for i in roots {
        trash[i].root = None;
        let mut pending = std::mem::take(&mut children[i]);
        while let Some(child) = pending.pop() {
            trash[child].root = Some(trash[i].id.clone());
            pending.append(&mut children[child]);
        }
    }
}

#[derive(Debug)]
pub struct Diverged;
impl std::fmt::Display for Diverged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("本地与远端历史已分叉，未覆盖任何文章") }
}
impl std::error::Error for Diverged {}

#[derive(Debug)]
pub enum DraftConflict { Working, Staged, IncompleteIndex }
impl std::fmt::Display for DraftConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Working => "本地修改与远端冲突，请手动拉取",
            Self::Staged => "暂存区与远端冲突，请检查已暂存的修改",
            Self::IncompleteIndex => "无法合并暂存区，请检查已暂存的修改",
        })
    }
}
impl std::error::Error for DraftConflict {}

/// Only Apply needs exclusive access to the working tree.
pub enum PullPlan { Current, Review(Arc<MergePlan>), Apply(Box<PullUpdate>) }

pub struct PullUpdate { pull: PreparedPull, remote: Oid, index: Oid, next: Oid }

pub enum PullResult { Updated(bool), Review(Arc<MergePlan>) }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeChoice { Local, Remote, Both, Edit(String), EditRemote(String), Parent(Option<String>) }

impl MergeChoice {
    /// Keep the selected side across successive changes to the plain-text field.
    pub fn edited(previous: Option<&Self>, value: String) -> Self {
        if matches!(previous, Some(Self::Remote | Self::EditRemote(_))) { Self::EditRemote(value) }
        else { Self::Edit(value) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeKind { Body, Title, Parent, Deletion, Image, Drawing, Attachment, Properties, File }

#[derive(Default)]
pub struct MergeSide {
    pub context: [Option<String>; 2], pub text: String, pub blocks: Vec<Block>, pub preview: Option<String>, pub deleted: bool, pub trashed: bool,
}
impl MergeSide {
    fn text(text: String) -> Self { Self { text, ..Default::default() } }
}

pub struct MergeConflict {
    pub id: String, pub title: String, pub kind: MergeKind,
    pub local: MergeSide, pub remote: MergeSide, pub base: Option<MergeSide>,
    pub editable: bool, pub both: bool,
    op: Operation,
}

enum Operation {
    Whole(Box<[Option<Entry>; 2]>),
    Title, Parent([Option<String>; 2]), Header(Box<Document>),
    Body { range: std::ops::Range<usize>, remote: Vec<Block> },
    Properties(Box<Note>), Extra(BTreeMap<String, serde_json::Value>),
    File(String, Option<Oid>),
    Drawing(String),
}

enum MergeMode { Commits, Staged, Working { index: Oid } }

pub struct MergePlan {
    mode: MergeMode, sources: [Oid; 2],
    removed: BTreeMap<String, RemovedAsset>,
    pull: PreparedPull, draft: Snapshot, bodies: BTreeMap<String, Document>,
    conflicts: Vec<MergeConflict>, automatic: Vec<String>, parents: BTreeMap<String, String>,
}

// Deleting a block can leave the old asset in the tree. Resolve its bytes
// from the same side as the reference, including when the block was moved.
struct RemovedAsset { retained: Oid, deleted: Option<Oid> }

#[derive(Clone, PartialEq)]
struct Entry {
    note: Note, trash: Option<(u64, Option<String>)>, body: Oid, assets: BTreeMap<String, Oid>,
}

#[derive(Clone, Default)]
struct Snapshot {
    notes: BTreeMap<String, Entry>, files: BTreeMap<String, Oid>, extra: BTreeMap<String, serde_json::Value>,
}

impl LibraryRepo {
    fn snapshot(&self, tree: Oid) -> Result<Snapshot> {
        let tree = self.repo.find_tree(tree)?;
        let mut files = tree_files(&self.repo, &tree)?;
        validate_tree(&self.repo, &files)?;
        self.validate_commit_assets(&files, None)?;
        let manifest = Manifest::parse(self.repo.find_blob(files.remove(MANIFEST).unwrap())?.content())?;
        let mut notes = BTreeMap::new();
        let active = manifest.notes.into_iter().map(|n| (n, None));
        let trash = manifest.trash.into_iter().map(|t| (Note { id: t.id, title: t.title, filename: t.filename, parent: t.parent,
            created: t.created, modified: t.modified, options: t.options, extra: t.extra }, Some((t.deleted, t.root))));
        for (note, trash) in active.chain(trash) {
            let body = files.remove(&format!("{NOTES}/{}", note.filename)).context("缺少文档正文")?;
            notes.insert(note.id.clone(), Entry { note, trash, body, assets: BTreeMap::new() });
        }
        files.retain(|path, oid| {
            if let Some(entry) = crate::store::explicit_owner(path).and_then(|id| notes.get_mut(id)) {
                entry.assets.insert(path.clone(), *oid); false
            } else { true }
        });
        Ok(Snapshot { notes, files, extra: manifest.extra })
    }

    pub fn prepare_manual_pull(&self, auth: &Auth) -> Result<PullPlan> {
        let (config, target) = self.fetch_pull(auth)?;
        let previous = self.head_oid();
        if previous == Oid::ZERO_SHA1 || previous == target.id() || self.repo.graph_descendant_of(target.id(), previous)?
            || self.repo.graph_descendant_of(previous, target.id())? {
            let Some(pull) = self.prepare_pull(config, target, None, auth)? else { return Ok(PullPlan::Current) };
            return self.plan_drafts(pull)
        }
        let ancestor = self.repo.merge_base(previous, target.id()).context("本地和远端没有可用于同步的共同历史")?;
        let base = self.repo.find_commit(ancestor)?.tree_id();
        let local = self.repo.find_commit(previous)?.tree_id();
        let remote = target.tree_id();
        self.download_assets(&config, auth, &target)?;
        let pull = PreparedPull { root: self.root.clone(), config, previous, target: target.id(), local: self.local_trees()? };
        let plan = self.merge_plan(&pull, MergeMode::Commits, base, local, remote)?;
        Ok(PullPlan::Review(Arc::new(plan)))
    }

    pub(super) fn local_trees(&self) -> Result<LocalTrees> {
        Ok(LocalTrees { index: self.index_tree()?.id(), working: self.working_tree(false)? })
    }

    fn merge_plan(&self, pull: &PreparedPull, mode: MergeMode, base: Oid, local: Oid, remote: Oid) -> Result<MergePlan> {
        let mut plan = MergePlan { pull: pull.clone(), sources: [remote, local], mode, removed: BTreeMap::new(), draft: Snapshot::default(),
            bodies: BTreeMap::new(), conflicts: vec![], automatic: vec![], parents: BTreeMap::new() };
        plan.prepare(self, &self.snapshot(base)?, &self.snapshot(local)?, &self.snapshot(remote)?)?;
        Ok(plan)
    }

    // Replay the staged changes first, then the edits made since staging. Neither
    // tree becomes a commit, and no intermediate version is checked out.
    pub(super) fn plan_drafts(&self, pull: PreparedPull) -> Result<PullPlan> {
        let target = self.repo.find_commit(pull.target)?.tree_id();
        if pull.previous == Oid::ZERO_SHA1 {
            return Ok(PullPlan::Apply(Box::new(PullUpdate { remote: pull.target, pull, index: target, next: target })))
        }
        let base = self.repo.find_commit(pull.previous)?.tree_id();
        let LocalTrees { index, working } = pull.local;
        let (index, next) = if base == target { (index, working) }
        else if base == index && base == working { (target, target) }
        else {
            self.cache_draft_assets(base, working)?;
            let plan = if index == working {
                self.merge_plan(&pull, MergeMode::Staged, base, index, target)?
            } else {
                let staged = if index == base { target } else {
                    let plan = self.merge_plan(&pull, MergeMode::Staged, base, index, target)
                        .context(DraftConflict::IncompleteIndex)?;
                    ensure!(plan.conflicts.is_empty(), DraftConflict::Staged);
                    self.resolved_tree(&plan, &[])?
                };
                self.merge_plan(&pull, MergeMode::Working { index: staged }, index, working, staged)?
            };
            if !plan.conflicts.is_empty() { return Ok(PullPlan::Review(Arc::new(plan))) }
            let next = self.resolved_tree(&plan, &[])?;
            (plan.result_index(next), next)
        };
        Ok(PullPlan::Apply(Box::new(PullUpdate { remote: pull.target, pull, index, next })))
    }

    // A conflict preview or a retained copy may need the original local bytes.
    fn cache_draft_assets(&self, base: Oid, working: Oid) -> Result<()> {
        let lfs = lfs::Lfs::new(self.repo.path());
        let base = self.repo.find_tree(base)?;
        let working = self.repo.find_tree(working)?;
        for delta in self.repo.diff_tree_to_tree(Some(&base), Some(&working), None)?.deltas() {
            let file = delta.new_file();
            if file.id().is_zero() { continue }
            let Some(path) = file.path().and_then(Path::to_str).filter(|p| is_asset_path(p)) else { continue };
            let blob = self.repo.find_blob(file.id())?;
            let pointer = Pointer::parse(blob.content())?.context("图片缺少 LFS 指针")?;
            lfs.store_from(&pointer, std::fs::File::open(safe_path(&self.root, path)?)?)?;
        }
        Ok(())
    }

    fn resolved_tree(&self, plan: &MergePlan, choices: &[MergeChoice]) -> Result<Oid> {
        let files = plan.resolve(self, choices)?;
        validate_tree(&self.repo, &files)?;
        self.validate_commit_assets(&files, None)?;
        self.write_library_tree(files)
    }

    pub(crate) fn apply_manual_update(&self, update: &PullUpdate) -> Result<()> {
        ensure!(self.upstream(&format!("refs/remotes/origin/{}", update.pull.config.branch))? == Some(update.remote),
            "同步期间本地文档库发生变化，请重试");
        self.apply_update(update, PULL_REFLOG)
    }

    pub(super) fn apply_update(&self, update: &PullUpdate, reflog: &str) -> Result<()> {
        let pull = &update.pull;
        let working = if pull.previous == Oid::ZERO_SHA1 {
            self.bootstrap_worktree()?.context("拉取期间本地内容发生变化，未覆盖文章")?
        } else { self.read_worktree(false, None)? };
        self.check_sync_branch()?;
        ensure!(self.root == pull.root && self.config()? == pull.config && self.head_oid() == pull.previous && self.index_tree()?.id() == pull.local.index
            && working.id == pull.local.working, "同步期间本地文档库发生变化，请重试");
        self.apply_pull_trees(pull, working, &self.repo.find_tree(update.index)?, &self.repo.find_tree(update.next)?, reflog)
    }

    pub fn prepare_merge(&self, plan: &MergePlan, choices: &[MergeChoice], message: &str, auth: &Auth) -> Result<Box<PullUpdate>> {
        let pull = &plan.pull;
        ensure!(choices.len() == plan.conflicts.len(), "请先确认所有冲突");
        let config = self.config()?;
        let check = || -> Result<()> {
            self.check_sync_branch()?;
            ensure!(self.root == pull.root && self.head_oid() == pull.previous && self.config()? == config
                && config.branch == pull.config.branch && config.remote == pull.config.remote
                && self.upstream(&format!("refs/remotes/origin/{}", config.branch))? == Some(pull.target),
                "合并期间版本已变化，请重新拉取");
            Ok(())
        };
        check()?;
        ensure!(self.local_trees()? == pull.local, "合并期间版本已变化，请重新拉取");
        if !plan.is_draft() {
            ensure!(!message.trim().is_empty(), "请填写提交说明");
            ensure!(!config.name.trim().is_empty() && !config.email.trim().is_empty(), "请先配置 Git 作者名称和邮箱");
        }
        let tree = self.repo.find_tree(self.resolved_tree(plan, choices)?)?;
        let lfs = lfs::Lfs::new(self.repo.path());
        for pointer in self.pointers(None, &tree)? { lfs.copy_to(&pointer, &mut std::io::sink())?; }
        ensure!(self.download_branch(&config, auth)? == Some(pull.target), "合并期间版本已变化，请重新拉取");
        check()?;
        if plan.is_draft() {
            return Ok(Box::new(PullUpdate { pull: PreparedPull { config, ..pull.clone() }, remote: pull.target,
                index: plan.result_index(tree.id()), next: tree.id() }))
        }
        let author = Signature::now(&config.name, &config.email)?;
        let target = self.repo.commit(None, &author, &author, message.trim(), &tree,
            &[&self.repo.find_commit(pull.previous)?, &self.repo.find_commit(pull.target)?])?;
        let merged = PreparedPull { target, config, ..pull.clone() };
        let PullPlan::Apply(mut update) = self.plan_drafts(merged)? else {
            anyhow::bail!("未提交的修改与合并结果冲突，本地文档未更改")
        };
        update.remote = pull.target;
        Ok(update)
    }

    // Drawing edits normally change only the LFS pointer. Deleting the last block
    // can leave that file in the tree, so neither a file nor an XML diff alone suffices.
    pub(super) fn deleted_drawing_edits(&self, id: &str, base: (Oid, &BTreeMap<String, Oid>),
        local: (Oid, &BTreeMap<String, Oid>), remote: (Oid, &BTreeMap<String, Oid>)) -> Result<BTreeSet<String>> {
        let ((base_body, base), (local_body, local), (remote_body, remote)) = (base, local, remote);
        if local_body == remote_body { return Ok(BTreeSet::new()); }
        let prefix = format!("{DRAWING}/{id}/");
        let mut paths = BTreeSet::new();
        for (path, oid) in base.range(prefix.clone()..).take_while(|(p, _)| p.starts_with(&prefix)) {
            if [local, remote].iter().any(|files| files.get(path).is_some_and(|v| v != oid)) { paths.insert(path.clone()); }
        }
        if paths.is_empty() { return Ok(paths); }
        let sources = |oid| -> Result<BTreeSet<String>> {
            let mut out = BTreeSet::new();
            self.body(oid)?.for_each_block(|block| if let BlockKind::Drawing(d) = &block.kind
                && let Some(path) = crate::store::relative_asset_path(&d.source) { out.insert(path); });
            Ok(out)
        };
        let (before, left, right) = (sources(base_body)?, sources(local_body)?, sources(remote_body)?);
        paths.retain(|p| {
            let edited = if left.contains(p) { local } else { remote };
            before.contains(p) && left.contains(p) != right.contains(p) && edited.get(p).is_some_and(|oid| *oid != base[p])
        });
        Ok(paths)
    }

    fn body(&self, oid: Oid) -> Result<Document> {
        docxml::parse(std::str::from_utf8(self.repo.find_blob(oid)?.content())?)
    }
}

impl MergePlan {
    pub fn is_draft(&self) -> bool { !matches!(self.mode, MergeMode::Commits) }
    fn result_index(&self, next: Oid) -> Oid {
        match self.mode { MergeMode::Working { index } => index, MergeMode::Staged => next, MergeMode::Commits => unreachable!() }
    }
    pub fn conflicts(&self) -> &[MergeConflict] { &self.conflicts }
    pub fn automatic(&self) -> &[String] { &self.automatic }
    pub fn parents(&self) -> &BTreeMap<String, String> { &self.parents }
    pub fn matches(&self, status: &Status) -> bool {
        status.local_trees == Some(self.pull.local) && status.branch == self.pull.config.branch && status.remote == self.pull.config.remote
            && status.head.as_deref() == Some(self.pull.previous.to_string().as_str())
            && status.remote_diff.as_ref().is_some_and(|d| d.range.after == self.pull.target)
    }

    fn prepare(&mut self, repo: &LibraryRepo, base: &Snapshot, local: &Snapshot, remote: &Snapshot) -> Result<()> {
        for (id, e) in remote.notes.iter().chain(&local.notes) {
            if e.trash.is_none() { self.parents.insert(id.clone(), e.note.title.clone()); }
        }
        let mut duplicates = BTreeSet::new();
        let mut seen = BTreeSet::new();
        for title in self.parents.values() {
            if !seen.insert(title.clone()) { duplicates.insert(title.clone()); }
        }
        for (id, title) in &mut self.parents {
            if duplicates.contains(title) { title.push_str(&format!(" · {}", &id[..8])); }
        }
        self.draft.extra = if let Some(v) = merge_value(&base.extra, &remote.extra, &local.extra) { v.clone() } else {
            self.conflicts.push(MergeConflict { id: String::new(), title: MANIFEST.into(), kind: MergeKind::Properties,
                local: MergeSide::text(serde_json::to_string_pretty(&local.extra)?), remote: MergeSide::text(serde_json::to_string_pretty(&remote.extra)?),
                base: None, editable: false, both: false, op: Operation::Extra(remote.extra.clone()) });
            local.extra.clone()
        };
        self.draft.files = self.files(repo, "", "", &base.files, &local.files, &remote.files)?;
        let ids: BTreeSet<_> = base.notes.keys().chain(local.notes.keys()).chain(remote.notes.keys()).collect();
        for id in ids {
            let (b, l, r) = (base.notes.get(id), local.notes.get(id), remote.notes.get(id));
            let entry = if let Some(v) = merge_value(b, r, l) { v.cloned() }
                else if let (Some(b), Some(l), Some(r)) = (b, l, r)
                    && l.trash.is_some() == r.trash.is_some() {
                    Some(self.note(repo, b, l, r)?)
                } else {
                    let side = |e: Option<&Entry>| -> Result<MergeSide> {
                        let Some(e) = e else { return Ok(MergeSide { deleted: true, ..Default::default() }) };
                        Ok(MergeSide { text: format!("{}\n{}", e.note.title, repo.body(e.body)?.plain_text()), trashed: e.trash.is_some(), ..Default::default() })
                    };
                    self.conflicts.push(MergeConflict { id: id.clone(), title: l.or(r).or(b).unwrap().note.title.clone(),
                        kind: if b.is_none() { MergeKind::Body } else { MergeKind::Deletion },
                        local: side(l)?, remote: side(r)?, base: Some(side(b)?), editable: false, both: l.is_some() || r.is_some(),
                        op: Operation::Whole(Box::new([l.cloned(), r.cloned()])) });
                    l.cloned()
                };
            if let Some(e) = entry { self.draft.notes.insert(id.clone(), e); }
        }
        self.check_locations(local, remote);
        let pending: BTreeSet<_> = self.conflicts.iter().map(|c| &c.id).collect();
        let ids: BTreeSet<_> = local.notes.keys().chain(remote.notes.keys()).collect();
        for id in ids {
            if !pending.contains(id) && base.notes.get(id) != remote.notes.get(id) && local.notes.get(id) != remote.notes.get(id)
                && let Some(e) = remote.notes.get(id).or_else(|| local.notes.get(id)) {
                self.automatic.push(e.note.title.clone());
            }
        }
        Ok(())
    }

    // Two valid moves can form a cycle together. A new child can also point
    // to a parent the other side trashed. Offer a way out before submission.
    fn check_locations(&mut self, local: &Snapshot, remote: &Snapshot) {
        let mut complete = BTreeSet::new();
        let mut repair = BTreeSet::new();
        let mut uncertain = BTreeSet::new();
        let mut handled = BTreeSet::new();
        for c in &self.conflicts {
            if c.kind == MergeKind::Parent { handled.insert(c.id.clone()); }
            if matches!(c.op, Operation::Whole(_)) { uncertain.insert(c.id.clone()); }
        }
        let active = |id: &str| self.draft.notes.get(id).filter(|e| e.trash.is_none());
        for id in self.draft.notes.keys() {
            let mut seen = BTreeSet::new();
            let mut current = id;
            while let Some(e) = active(current) {
                if complete.contains(current) { break }
                if !seen.insert(current) {
                    repair.extend(seen.iter().map(|id| (*id).clone()));
                    break
                }
                let Some(parent) = &e.note.parent else { break };
                if active(parent).is_none() || uncertain.contains(parent) { repair.insert(current.clone()); break }
                current = parent;
            }
            complete.extend(seen);
        }
        for id in &uncertain {
            for e in [local, remote].into_iter().filter_map(|s| s.notes.get(id)).filter(|e| e.trash.is_none()) {
                if e.note.parent.as_ref().is_some_and(|p| active(p).is_none() || uncertain.contains(p)) { repair.insert(id.clone()); }
            }
        }
        for id in repair.difference(&handled) {
            let parent = |s: &Snapshot| s.notes.get(id).filter(|e| e.trash.is_none()).and_then(|e| e.note.parent.clone());
            let parents = [parent(local), parent(remote)];
            let side = |p: &Option<String>| MergeSide::text(p.as_ref().and_then(|p| self.parents.get(p)).cloned().unwrap_or_default());
            self.conflicts.push(MergeConflict { id: id.clone(), title: self.parents[id].clone(), kind: MergeKind::Parent,
                local: side(&parents[0]), remote: side(&parents[1]), base: None, editable: false, both: false, op: Operation::Parent(parents) });
        }
        self.parents.retain(|id, _| active(id).is_some() || uncertain.contains(id));
    }

    fn note(&mut self, repo: &LibraryRepo, b: &Entry, l: &Entry, r: &Entry) -> Result<Entry> {
        let (id, title) = (&l.note.id, &l.note.title);
        let mut out = l.clone();
        let note = &mut out.note;
        note.modified = note.modified.max(r.note.modified);
        if let Some(t) = merge_value(&b.note.title, &r.note.title, title) { note.title.clone_from(t); }
        else {
            self.conflicts.push(MergeConflict { id: id.clone(), title: title.clone(), kind: MergeKind::Title,
                local: MergeSide::text(title.clone()), remote: MergeSide::text(r.note.title.clone()), base: Some(MergeSide::text(b.note.title.clone())),
                editable: true, both: false, op: Operation::Title });
        }
        if let Some(p) = merge_value(&b.note.parent, &r.note.parent, &l.note.parent) { note.parent.clone_from(p); }
        else {
            let side = |e: &Entry| MergeSide::text(e.note.parent.as_ref().map(|p| self.parents.get(p).unwrap_or(p).clone()).unwrap_or_default());
            self.conflicts.push(MergeConflict { id: id.clone(), title: title.clone(), kind: MergeKind::Parent,
                local: side(l), remote: side(r), base: Some(side(b)), editable: false, both: false, op: Operation::Parent([l.note.parent.clone(), r.note.parent.clone()]) });
        }
        let mut other = note.clone();
        let mut conflict = false;
        macro_rules! field {
            ($($f:ident).+) => {
                if let Some(v) = merge_value(&b.note.$($f).+, &r.note.$($f).+, &l.note.$($f).+) {
                    note.$($f).+.clone_from(v); other.$($f).+.clone_from(v);
                } else { conflict = true; other.$($f).+.clone_from(&r.note.$($f).+); }
            };
        }
        field!(created); field!(extra); field!(options.pinned); field!(options.starred); field!(options.order);
        field!(options.root_order); field!(options.width); field!(options.catalogue_closed); field!(options.reading);
        field!(options.info); field!(options.refs_hidden);
        if conflict {
            self.conflicts.push(MergeConflict { id: id.clone(), title: title.clone(), kind: MergeKind::Properties,
                local: MergeSide::text(serde_json::to_string_pretty(note)?), remote: MergeSide::text(serde_json::to_string_pretty(&other)?),
                base: None, editable: false, both: false, op: Operation::Properties(Box::new(other)) });
        }
        let drawings = repo.deleted_drawing_edits(id, (b.body, &b.assets), (l.body, &l.assets), (r.body, &r.assets))?;
        if drawings.is_empty() && let Some(body) = merge_value(b.body, r.body, l.body) { out.body = body; }
        else { self.merge_body(repo, b, l, r, &drawings)?; }
        out.assets = self.files(repo, id, title, &b.assets, &l.assets, &r.assets)?;
        Ok(out)
    }

    fn files(&mut self, repo: &LibraryRepo, id: &str, title: &str, b: &BTreeMap<String, Oid>, l: &BTreeMap<String, Oid>, r: &BTreeMap<String, Oid>) -> Result<BTreeMap<String, Oid>> {
        let mut files = BTreeMap::new();
        let paths: BTreeSet<_> = b.keys().chain(l.keys()).chain(r.keys()).collect();
        for path in paths {
            if let Some(asset) = self.removed.get(path) {
                if let Some(oid) = asset.deleted { files.insert(path.clone(), oid); }
                continue;
            }
            let (before, local, remote) = (b.get(path), l.get(path), r.get(path));
            let oid = if let Some(v) = merge_value(before, remote, local) {
                // A deletion on one side can remove both a block and its file.
                // Keep the pointer available if the user restores that block.
                if !id.is_empty() && v.is_none() && let Some(oid) = local.or(remote) { self.removed.insert(path.clone(), RemovedAsset { retained: *oid, deleted: None }); }
                v
            } else {
                let kind = match path.split('/').next() {
                    Some(DRAWING) => MergeKind::Drawing, Some(IMAGE) => MergeKind::Image, Some(FILES) => MergeKind::Attachment, _ => MergeKind::File,
                };
                let side = |oid: Option<&Oid>| -> Result<MergeSide> {
                    let Some(oid) = oid else { return Ok(MergeSide { deleted: true, ..Default::default() }) };
                    let blob = repo.repo.find_blob(*oid)?;
                    if !is_asset_path(path) { return Ok(MergeSide::text(String::from_utf8_lossy(blob.content()).into_owned())) }
                    let pointer = Pointer::parse(blob.content())?.context("图片缺少 LFS 指针")?;
                    let preview = match kind {
                        MergeKind::Drawing => Some(pointer.drawing_source()),
                        MergeKind::Image => Some(repo.root.join(repo.preview_asset(path, &pointer)?).to_string_lossy().into_owned()),
                        _ => None,
                    };
                    let name = path.rsplit('/').next().unwrap_or(path);
                    Ok(MergeSide { text: format!("{name} · {} B · {}", pointer.size, &pointer.oid[..8]), preview, ..Default::default() })
                };
                self.conflicts.push(MergeConflict { id: id.into(), title: if id.is_empty() { path.clone() } else { title.into() }, kind,
                    local: side(local)?, remote: side(remote)?, base: None, editable: false,
                    both: !id.is_empty() && local.is_some() && remote.is_some(), op: Operation::File(path.clone(), remote.copied()) });
                local
            };
            if let Some(oid) = oid { files.insert(path.clone(), *oid); }
        }
        Ok(files)
    }

    fn resolve(&self, repo: &LibraryRepo, choices: &[MergeChoice]) -> Result<BTreeMap<String, Oid>> {
        use MergeChoice::*;
        let mut out = self.draft.clone();
        let mut bodies = self.bodies.clone();
        let mut parents = vec![];
        let mut deleted_drawings = BTreeSet::new();
        // Resolve splices from the end so that earlier ranges stay valid.
        for (c, choice) in self.conflicts.iter().zip(choices).rev() {
            let id = &c.id;
            if let Operation::Drawing(path) = &c.op {
                let side = match choice { Local => &c.local, Remote => &c.remote, _ => anyhow::bail!("画板冲突请选择本地或远程版本") };
                if side.deleted { deleted_drawings.insert(path.clone()); }
                continue;
            }
            if choice == &Local && c.kind != MergeKind::Parent { continue }
            ensure!(choice != &Both || c.both, "此冲突不能保留两份");
            match (&c.op, choice) {
                (Operation::Whole(sides), Remote | Both) => {
                    let [local, remote] = sides.as_ref();
                    // Accept the stronger deletion (purge before trash), copying the surviving body.
                    let (original, copy) = if choice == &Remote { (remote, None) }
                        else if remote.is_none() || (local.is_some() && c.remote.trashed) { (remote, local.as_ref()) }
                        else { (local, remote.as_ref()) };
                    out.notes.remove(id);
                    if let Some(e) = original { out.notes.insert(id.clone(), e.clone()); }
                    if let Some(e) = copy {
                        let mut copy = e.clone();
                        let new_id = uuid::Uuid::new_v4().to_string();
                        let mut doc = repo.body(copy.body)?;
                        let mut paths = HashMap::new();
                        copy.assets = copy.assets.into_iter().map(|(path, oid)| {
                            let new = path.replacen(&format!("/{id}/"), &format!("/{new_id}/"), 1);
                            paths.insert(path, new.clone());
                            (new, oid)
                        }).collect();
                        for src in doc.asset_sources() {
                            let decoded = crate::markdown::percent_decode(src.split(['#', '?']).next().unwrap_or_default());
                            if let Some(path) = crate::store::relative_asset_path(&decoded).or_else(|| crate::store::absolute_asset_suffix(&decoded))
                                && let Some(new) = paths.get(&path).cloned() { paths.insert(src, new); }
                        }
                        Store::remap_git_assets(&mut doc, &paths);
                        copy.note.id = new_id.clone();
                        copy.note.filename = format!("{new_id}.xml");
                        copy.note.title.push_str(" (2)");
                        copy.note.parent = None;
                        copy.trash = None;
                        doc.title = RichText::plain(&copy.note.title);
                        bodies.insert(new_id.clone(), doc);
                        out.notes.insert(new_id, copy);
                    }
                }
                (Operation::Extra(extra), Remote) => out.extra.clone_from(extra),
                (Operation::File(path, oid), Remote | Both) => {
                    let files = if id.is_empty() { &mut out.files } else { &mut out.notes.get_mut(id).unwrap().assets };
                    if choice == &Both {
                        let (dir, name) = path.split_once('/').unwrap();
                        let name = name.rsplit('/').next().unwrap();
                        let ext = Path::new(name).extension().and_then(|s| s.to_str()).map(|s| format!(".{s}")).unwrap_or_default();
                        let src = format!("{dir}/{id}/{}{ext}", uuid::Uuid::new_v4());
                        files.insert(src.clone(), oid.context("缺少远端资源")?);
                        let doc = match bodies.entry(id.clone()) {
                            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                            std::collections::btree_map::Entry::Vacant(e) => e.insert(repo.body(out.notes[id].body)?),
                        };
                        let kind = match dir {
                            DRAWING => BlockKind::Drawing(crate::model::Drawing { source: src, preview: String::new(), width: 640, height: 360 }),
                            IMAGE => BlockKind::Image { src_kind: "path".into(), src, width: None, height: None, crop: None, caption: None },
                            _ => BlockKind::File(crate::model::FileBlock { src_kind: "path".into(), src, name: name.into(), view: crate::model::FileView::Card }),
                        };
                        doc.blocks.push(Block::new(kind, RichText::default()));
                    } else if let Some(oid) = oid { files.insert(path.clone(), *oid); }
                    else { files.remove(path); }
                }
                (Operation::Title, Remote | Edit(_) | EditRemote(_)) => {
                    let title = if let Edit(text) | EditRemote(text) = choice { text } else { &c.remote.text };
                    out.notes.get_mut(id).unwrap().note.title.clone_from(title);
                }
                (Operation::Parent(sides), Local | Remote | Parent(_)) => {
                    let p = if let Parent(parent) = choice { parent } else { &sides[usize::from(choice == &Remote)] };
                    parents.push((id, p));
                }
                (Operation::Properties(other), Remote) => {
                    let note = &mut out.notes.get_mut(id).unwrap().note;
                    note.created = other.created;
                    note.extra.clone_from(&other.extra);
                    note.options.clone_from(&other.options);
                }
                (Operation::Header(other), Remote) => {
                    let doc = bodies.get_mut(id).unwrap();
                    doc.icon.clone_from(&other.icon);
                    doc.cover.clone_from(&other.cover);
                    doc.title.clone_from(&other.title);
                }
                (Operation::Body { range, remote }, Remote | Edit(_) | EditRemote(_) | Both) => {
                    let doc = bodies.get_mut(id).unwrap();
                    if let Edit(text) | EditRemote(text) = choice {
                        ensure!(c.editable, "此冲突无法直接编辑");
                        let mut blocks = if range.is_empty() || matches!(choice, EditRemote(_)) { remote.clone() } else { doc.blocks[range.clone()].to_vec() };
                        ensure!(!blocks.is_empty(), "无法编辑已删除的正文");
                        body::edit(&mut blocks, text);
                        doc.blocks.splice(range.clone(), blocks);
                    } else {
                        let start = if choice == &Both { range.end } else { range.start };
                        doc.blocks.splice(start..range.end, remote.clone());
                    }
                }
                _ => anyhow::bail!("无效的冲突处理选项"),
            }
        }
        for (id, parent) in parents {
            if let Some(e) = out.notes.get_mut(id).filter(|e| e.trash.is_none()) { e.note.parent.clone_from(parent); }
        }
        let mut manifest = Manifest { extra: out.extra, ..Default::default() };
        for (id, e) in out.notes {
            let note = e.note;
            let oid = if let Some(doc) = bodies.get_mut(&id) {
                if !deleted_drawings.is_empty() { body::remove_drawings(&mut doc.blocks, &deleted_drawings); }
                repo.repo.blob(docxml::serialize(doc).as_bytes())?
            } else { e.body };
            out.files.insert(format!("{NOTES}/{}", note.filename), oid);
            out.files.extend(e.assets);
            if !self.removed.is_empty() {
                for path in repo.note_assets(oid)? {
                    if let Some(asset) = self.removed.get(&path) { out.files.insert(path, asset.retained); }
                }
            }
            if let Some((deleted, root)) = e.trash {
                manifest.trash.push(Deleted { id, title: note.title, filename: note.filename, parent: note.parent, created: note.created,
                    modified: note.modified, deleted, root, options: note.options, extra: note.extra });
            } else { manifest.notes.push(note); }
        }
        manifest.validate().context("合并后的文档层级无效")?;
        regroup_trash(&mut manifest.trash);
        // Avoid leaving a formatting-only change when the chosen metadata matches an input.
        for source in self.sources {
            let id = repo.repo.find_tree(source)?.get_name(MANIFEST).context("缺少文档库清单 metadata.json")?.id();
            let mut original = Manifest::parse(repo.repo.find_blob(id)?.content())?;
            original.notes.sort_by(|a, b| a.id.cmp(&b.id));
            original.trash.sort_by(|a, b| a.id.cmp(&b.id));
            if original == manifest {
                out.files.insert(MANIFEST.into(), id);
                return Ok(out.files)
            }
        }
        out.files.insert(MANIFEST.into(), repo.repo.blob(&serde_json::to_vec_pretty(&manifest)?)?);
        Ok(out.files)
    }
}
