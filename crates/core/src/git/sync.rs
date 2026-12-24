//! Replay local commits and keep remaining drafts without checking out intermediate trees.
use super::*;
use crate::manifest::{Deleted, Note};

pub struct CommitAndPush {
    pub committed: bool,
    pub integrated: bool,
    pub sync: Result<()>,
}

impl LibraryRepo {
    pub(crate) fn check_sync_branch(&self) -> Result<()> {
        ensure!(self.repo.state() == git2::RepositoryState::Clean, "请先完成当前 Git 操作，再同步");
        ensure!(self.repo.find_reference("HEAD")?.symbolic_target()?.is_some_and(|r| r.starts_with("refs/heads/")),
            "请切换到本地分支后再同步");
        Ok(())
    }

    /// Prepare the entire integration in the object database before touching the index or worktree.
    pub(crate) fn integrate_for_push(&self, auth: &Auth) -> Result<bool> {
        let config = self.config()?;
        validate_remote(&config.remote)?;
        let local = self.repo.head()?.peel_to_commit()?;
        let remote = self.fetch_for_sync(&config, auth)?;
        let Some(remote) = remote else { return Ok(false) };
        if remote == local.id() || self.repo.graph_descendant_of(local.id(), remote)? { return Ok(false) }
        let upstream = self.repo.find_commit(remote)?;
        let upstream_files = tree_files(&self.repo, &upstream.tree()?)?;
        validate_tree(&self.repo, &upstream_files)?;
        let base = self.repo.find_commit(self.repo.merge_base(local.id(), remote)?)?.tree()?;
        self.validate_commit_assets(&upstream_files, Some(&base))?;
        let tip = if self.repo.graph_descendant_of(remote, local.id())? { remote }
            else { self.replay_local_commits(local.id(), remote, &config)? };
        let tip = self.repo.find_commit(tip)?;
        let before = local.tree()?;
        let target = tip.tree()?;
        let index = self.index_tree()?;
        let working = self.repo.find_tree(self.working_tree(false)?)?;
        let merged_index = self.repo.find_tree(self.merge_library_trees(&before, &target, &index)?)?;
        let merged_working = self.repo.find_tree(self.merge_library_trees(&before, &target, &working)?)?;
        let previous_files = tree_files(&self.repo, &working)?;
        let next_files = tree_files(&self.repo, &merged_working)?;
        validate_tree(&self.repo, &next_files)?;
        validate_tree(&self.repo, &tree_files(&self.repo, &merged_index)?)?;
        // Local commits can reference new LFS objects the server doesn't have yet.
        self.download_assets(&config, auth, &upstream)?;
        let updates = file_updates(&previous_files, &next_files);
        self.check_sync_branch()?;
        ensure!(self.head_oid() == local.id() && self.config()? == config && self.index_tree()?.id() == index.id()
            && self.working_tree(false)? == working.id(), "同步期间本地文档库发生变化，请重试");
        self.apply_updates(&updates, &merged_index, tip.id(), &config.branch, local.id(), "Otter: integrate before push")?;
        Ok(true)
    }

    fn fetch_for_sync(&self, config: &Config, auth: &Auth) -> Result<Option<Oid>> {
        let tracking = format!("refs/remotes/origin/{}", config.branch);
        let named = self.repo.config()?.get_string("remote.origin.url").is_ok_and(|url| url == config.remote);
        let previous = if named {
            match self.repo.refname_to_id(&tracking) {
                Ok(id) => Some(id),
                Err(err) if err.code() == git2::ErrorCode::NotFound => None,
                Err(err) => return Err(err.into()),
            }
        } else { None };
        let remote = self.download_branch(config, auth)?;
        if let Some(previous) = previous {
            let target = remote.context("远端分支已删除或历史被改写，无法自动同步")?;
            ensure!(target == previous || self.repo.graph_descendant_of(target, previous)?, "远端分支已删除或历史被改写，无法自动同步");
        }
        if named && let Some(id) = remote && Some(id) != previous {
            self.repo.reference_matching(&tracking, id, true, previous.unwrap_or(Oid::ZERO_SHA1), "Otter: fetch before push")?;
        }
        Ok(remote)
    }

    fn replay_local_commits(&self, local: Oid, remote: Oid, config: &Config) -> Result<Oid> {
        let base = self.repo.merge_base(local, remote).context("本地和远端没有可用于同步的共同历史")?;
        let mut commits = Vec::new();
        let mut current = self.repo.find_commit(local)?;
        while current.id() != base {
            ensure!(current.parent_count() == 1, "分叉的本地历史包含合并提交，无法自动同步");
            let parent = current.parent(0)?;
            commits.push(current);
            current = parent;
        }
        let committer = Signature::now(&config.name, &config.email)?;
        let mut onto = self.repo.find_commit(remote)?;
        for commit in commits.into_iter().rev() {
            let tree = self.merge_library_trees(&current.tree()?, &onto.tree()?, &commit.tree()?)?;
            if tree != onto.tree_id() {
                let tree = self.repo.find_tree(tree)?;
                let files = tree_files(&self.repo, &tree)?;
                validate_tree(&self.repo, &files)?;
                self.validate_commit_assets(&files, Some(&onto.tree()?))?;
                let id = self.repo.commit(None, &commit.author(), &committer, commit.message_raw()?, &tree, &[&onto])?;
                onto = self.repo.find_commit(id)?;
            }
            current = commit;
        }
        Ok(onto.id())
    }

    fn merge_library_trees(&self, base: &git2::Tree<'_>, remote: &git2::Tree<'_>, local: &git2::Tree<'_>) -> Result<Oid> {
        if let Some(tree) = merge_value(base.id(), remote.id(), local.id()) { return Ok(tree) }
        let mut base = LibraryTree::read(&self.repo, base)?;
        let mut remote = LibraryTree::read(&self.repo, remote)?;
        let mut local = LibraryTree::read(&self.repo, local)?;
        let base_notes = take_notes(&base.manifest, &mut base.files);
        let remote_notes = take_notes(&remote.manifest, &mut remote.files);
        let local_notes = take_notes(&local.manifest, &mut local.files);
        let ids: BTreeSet<_> = base_notes.keys().chain(remote_notes.keys()).chain(local_notes.keys()).copied().collect();
        let extra = merge_value(&base.manifest.extra, &remote.manifest.extra, &local.manifest.extra).context("同步冲突：metadata.json")?;
        let mut merged = Manifest::default();
        merged.extra.clone_from(extra);
        let mut files = BTreeMap::new();
        for id in ids {
            let (b, r, l) = (base_notes.get(id), remote_notes.get(id), local_notes.get(id));
            if let (Some(old), Some(left), Some(right)) = (b.and_then(|n| n.body), l.and_then(|n| n.body), r.and_then(|n| n.body)) {
                ensure!(self.deleted_drawing_edits(id, (old, &base.files), (left, &local.files), (right, &remote.files))?.is_empty(),
                    "同步冲突：{} ({id})", local_notes[id].title());
            }
            let note = merge_value(b, r, l).with_context(|| {
                let title = l.or(r).or(b).map_or(id, |n| n.title());
                format!("同步冲突：{title} ({id})")
            })?;
            if let Some(note) = note {
                if let Some(body) = note.body { files.insert(note.path(), body); }
                match note.meta { NoteMeta::Active(n) => merged.notes.push(n.clone()), NoteMeta::Trashed(t) => merged.trash.push(t.clone()) }
            }
        }
        let active: BTreeSet<_> = merged.notes.iter().map(|n| n.id.as_str()).collect();
        for note in &merged.notes {
            ensure!(note.parent.as_deref().is_none_or(|p| active.contains(p)), "同步冲突：{} ({}) 的父文档已被移除", note.title, note.id);
        }
        merged.validate().context("合并后的文档层级无效")?;
        let manifest = if let Some(tree) = [&local, &remote, &base].into_iter().find(|tree| tree.manifest == merged) { tree.manifest_oid }
            else { self.repo.blob(&serde_json::to_vec_pretty(&merged)?)? };
        files.insert(MANIFEST.into(), manifest);
        let paths: BTreeSet<_> = base.files.keys().chain(remote.files.keys()).chain(local.files.keys()).collect();
        for path in paths {
            if let Some(oid) = merge_value(base.files.get(path), remote.files.get(path), local.files.get(path))
                .with_context(|| format!("同步冲突：{path}"))? { files.insert(path.clone(), *oid); }
        }
        self.write_library_tree(files)
    }

    pub(super) fn write_library_tree(&self, files: BTreeMap<String, Oid>) -> Result<Oid> {
        let mut index = Index::new()?;
        for (path, id) in files {
            index.add(&IndexEntry { ctime: IndexTime::new(0, 0), mtime: IndexTime::new(0, 0), dev: 0, ino: 0,
                mode: 0o100644, uid: 0, gid: 0, file_size: 0, id, flags: 0, flags_extended: 0, path: path.into_bytes() })?;
        }
        Ok(index.write_tree_to(&self.repo)?)
    }
}

pub(super) fn merge_value<T: PartialEq>(base: T, remote: T, local: T) -> Option<T> {
    if local == base { Some(remote) }
    else if remote == base || remote == local { Some(local) }
    else { None }
}

struct LibraryTree { manifest: Manifest, manifest_oid: Oid, files: BTreeMap<String, Oid> }

impl LibraryTree {
    fn read(repo: &Repository, tree: &git2::Tree<'_>) -> Result<Self> {
        let mut files = tree_files(repo, tree)?;
        let manifest_oid = files.remove(MANIFEST).context("缺少文档库清单 metadata.json")?;
        let manifest = Manifest::parse(repo.find_blob(manifest_oid)?.content()).context("文档库清单无法自动合并")?;
        files.retain(|path, _| !is_internal_path(path));
        Ok(Self { manifest, manifest_oid, files })
    }
}

fn take_notes<'a>(manifest: &'a Manifest, files: &mut BTreeMap<String, Oid>) -> BTreeMap<&'a str, NoteVersion<'a>> {
    let mut notes = BTreeMap::new();
    for (id, meta) in manifest.notes.iter().map(|n| (n.id.as_str(), NoteMeta::Active(n)))
        .chain(manifest.trash.iter().map(|n| (n.id.as_str(), NoteMeta::Trashed(n)))) {
        let mut note = NoteVersion { meta, body: None };
        note.body = files.remove(&note.path());
        notes.insert(id, note);
    }
    notes
}

#[derive(PartialEq)]
struct NoteVersion<'a> { meta: NoteMeta<'a>, body: Option<Oid> }

#[derive(PartialEq)]
enum NoteMeta<'a> { Active(&'a Note), Trashed(&'a Deleted) }

impl NoteVersion<'_> {
    fn title(&self) -> &str { match self.meta { NoteMeta::Active(n) => &n.title, NoteMeta::Trashed(n) => &n.title } }
    fn path(&self) -> String { match self.meta {
        NoteMeta::Active(n) => format!("{NOTES}/{}", n.filename),
        NoteMeta::Trashed(n) => n.body_rel(),
    } }
}
