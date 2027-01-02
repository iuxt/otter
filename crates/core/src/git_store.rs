//! Git operations on UUID file names and shared library metadata.
use super::*;
use std::collections::BTreeSet;

impl Store {
    pub fn git_enabled(&self) -> bool { self.root.join(".git").is_dir() && self.root.join(crate::git::MANIFEST).is_file() }
    pub fn library_root(&self) -> &Path { &self.root }

    pub(super) fn initialize_library_git(&mut self) -> Result<()> {
        let path = self.root.join(".git");
        let _lock = self.begin_write()?;
        let repo = match path.symlink_metadata() {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => crate::git::LibraryRepo::open(&self.root)?,
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => crate::git::LibraryRepo::init(&self.root)?,
            Err(e) => return Err(e.into()),
        };
        repo.migrate_config()
    }

    pub fn git_commit(&mut self, message: &str) -> Result<Option<String>> {
        self.git_commit_restoring(message, &mut BTreeSet::new())
    }

    pub fn git_commit_restoring(&mut self, message: &str, restored: &mut BTreeSet<String>) -> Result<Option<String>> {
        self.git_commit_scope(message, crate::git::CommitScope::Auto, restored)
    }

    pub fn git_commit_reviewed(&mut self, message: &str, plan: crate::git::CommitPlan, restored: &mut BTreeSet<String>) -> Result<Option<String>> {
        self.git_commit_scope(message, crate::git::CommitScope::Reviewed(plan), restored)
    }

    fn git_commit_scope(&mut self, message: &str, scope: crate::git::CommitScope, restored: &mut BTreeSet<String>) -> Result<Option<String>> {
        let _lock = self.begin_write()?;
        let repo = crate::git::LibraryRepo::open(&self.root)?;
        self.commit_restoring(&repo, message, scope, restored)
    }

    fn commit_restoring(&mut self, repo: &crate::git::LibraryRepo, message: &str, scope: crate::git::CommitScope, restored: &mut BTreeSet<String>) -> Result<Option<String>> {
        let result = repo.commit_changes(message, scope, restored);
        for (id, meta) in &self.index {
            if restored.contains(&meta.rel) { self.parsed.remove(id); self.forget_loaded(id); }
        }
        result
    }

    pub fn git_commit_and_push(&mut self, message: &str, auth: &crate::git::Auth, restored: &mut BTreeSet<String>) -> Result<crate::git::CommitAndPush> {
        let lock = self.begin_write()?;
        let repo = crate::git::LibraryRepo::open(&self.root)?;
        repo.check_sync_branch()?;
        let committed = self.commit_restoring(&repo, message, crate::git::CommitScope::Auto, restored)?.is_some();
        let mut integrated = false;
        let sync = (|| {
            integrated = repo.integrate_for_push(auth)?;
            repo.push(auth)
        })();
        drop(lock);
        let sync = if integrated { self.reload_after_git().and(sync) } else { sync };
        Ok(crate::git::CommitAndPush { committed, integrated, sync })
    }

    pub fn git_stage(&mut self, path: &str, stage: bool) -> Result<()> {
        let _lock = self.begin_write()?;
        let repo = crate::git::LibraryRepo::open(&self.root)?;
        if stage { repo.stage(path) } else { repo.unstage(path) }
    }

    pub fn git_stage_all(&mut self, stage: bool) -> Result<()> {
        let _lock = self.begin_write()?;
        let repo = crate::git::LibraryRepo::open(&self.root)?;
        if stage { repo.stage_all() } else { repo.unstage_all() }
    }

    pub fn git_discard(&mut self, path: &str) -> Result<()> {
        self.git_discard_checked(path, None)
    }

    pub fn git_discard_reviewed(&mut self, plan: &crate::git::DiscardPlan) -> Result<()> {
        self.git_discard_checked(plan.path(), Some(plan))
    }

    fn git_discard_checked(&mut self, path: &str, reviewed: Option<&crate::git::DiscardPlan>) -> Result<()> {
        let lock = self.begin_write()?;
        crate::git::LibraryRepo::open(&self.root)?.discard_checked(path, reviewed)?;
        self.parsed.clear();
        self.loaded.borrow_mut().clear(); self.loaded_titles.borrow_mut().clear();
        drop(lock);
        let _lock = self.begin_write()?;
        Ok(())
    }

    pub fn git_versions(&self, id: &str) -> Result<Vec<crate::versions::Version>> {
        Self::git_versions_at(&self.root, id, || true)
    }

    pub fn git_versions_at(root: &Path, id: &str, current: impl Fn() -> bool) -> Result<Vec<crate::versions::Version>> {
        crate::git::LibraryRepo::open(root)?.history_while(Some(id), 80, current).map(|commits| commits.into_iter().map(|c| {
            let ms = c.time.max(0) as u64 * 1000;
            crate::versions::Version { name: format!("git:{ms}-{}", c.id), ms, size: 0, label: Some(format!("Git · {}", c.message)) }
        }).collect())
    }

    pub(super) fn git_version_document(&self, id: &str, commit: &str, preview: bool) -> Result<Document> {
        let repo = crate::git::LibraryRepo::open(&self.root)?;
        let text = repo.revision(commit, id)?;
        let mut doc = self.parse_doc(id, &text)?;
        if text.contains("href=") {
            let paths = repo.revision_paths(commit)?;
            let dir = paths.get(id).map(|p| parent_rel(p)).unwrap_or("");
            let by_path: HashMap<_, _> = paths.iter().map(|(id, path)| (path.as_str(), id.as_str())).collect();
            layout::each_inline(&mut doc, &mut |inline| {
                if let Some(link) = inline.doc_link().cloned() && let Some(href) = docxml::doc_link_href(&inline.xml)
                    && let Some(target) = layout::resolve(dir, &href).and_then(|p| by_path.get(p.as_str()).copied()) {
                    *inline = docxml::to_inline(crate::model::InlineKind::DocLink(crate::model::InlineDocLink { id: target.into(), title: link.title }));
                }
            });
        }
        if let Some(title) = repo.revision_title(commit, id)? && doc.title.text != title { doc.title = crate::model::RichText::plain(title); }
        let mut sources = doc.asset_sources_including_drawings(!preview);
        if let Some(cover) = &doc.cover { sources.push(cover.src.clone()); }
        let mut paths = HashMap::new();
        for source in sources {
            if let Some(path) = repo.revision_asset(commit, &source)? { paths.insert(source, path); }
        }
        let drawing_paths = preview.then(|| {
            let mut drawings = HashMap::new();
            doc.for_each_block(|b| if let crate::model::BlockKind::Drawing(d) = &b.kind {
                for source in [&d.source, &d.preview].into_iter().filter(|s| !s.is_empty()) {
                    drawings.entry(source.clone()).or_insert_with(|| repo.revision_drawing_asset(commit, source).ok().flatten().unwrap_or_default());
                }
            });
            drawings
        });
        rewrite_asset_sources(&mut doc.blocks, &paths, drawing_paths.as_ref().unwrap_or(&paths));
        rewrite_asset_text(&mut doc.title, &paths);
        if let Some(cover) = &mut doc.cover && let Some(path) = paths.get(&cover.src) { cover.src = path.clone(); }
        Ok(doc)
    }

    pub fn enable_git(&mut self) -> Result<()> {
        crate::git::LibraryRepo::check_location(&self.root)?;
        let _lock = self.begin_write()?;
        crate::git::LibraryRepo::init(&self.root)?;
        Ok(())
    }

    /// Network and worktree writes share the same lock as normal document saves.
    pub fn git_pull(&mut self, auth: &crate::git::Auth) -> Result<bool> {
        self.finish_git_pull(|repo| repo.pull(auth))
    }

    pub fn git_pull_or_plan(&mut self, auth: &crate::git::Auth) -> Result<crate::git::PullResult> {
        use crate::git::{LibraryRepo, PullPlan, PullResult};
        match LibraryRepo::open(&self.root)?.prepare_manual_pull(auth)? {
            PullPlan::Current => Ok(PullResult::Updated(false)),
            PullPlan::Review(plan) => Ok(PullResult::Review(plan)),
            PullPlan::Apply(update) => { self.git_apply_update(&update)?; Ok(PullResult::Updated(true)) },
        }
    }

    pub fn git_merge(&mut self, plan: &crate::git::MergePlan, choices: &[crate::git::MergeChoice], message: &str, auth: &crate::git::Auth) -> Result<()> {
        let update = crate::git::LibraryRepo::open(&self.root)?.prepare_merge(plan, choices, message, auth)?;
        self.git_apply_update(&update)
    }

    pub fn git_apply_update(&mut self, update: &crate::git::PullUpdate) -> Result<()> {
        self.finish_git_pull(|repo| repo.apply_manual_update(update).map(|_| true)).map(|_| ())
    }

    pub(crate) fn remap_git_assets(doc: &mut Document, paths: &HashMap<String, String>) {
        rewrite_asset_sources(&mut doc.blocks, paths, paths);
        rewrite_asset_text(&mut doc.title, paths);
        if let Some(cover) = &mut doc.cover && let Some(path) = paths.get(&cover.src) { cover.src = path.clone(); }
    }

    pub fn git_apply_auto_pull(&mut self, pull: crate::git::PreparedPull) -> Result<bool> {
        self.finish_git_pull(|repo| repo.apply_auto_pull(pull))
    }

    fn finish_git_pull(&mut self, pull: impl FnOnce(crate::git::LibraryRepo) -> Result<bool>) -> Result<bool> {
        let lock = self.begin_write()?;
        let changed = pull(crate::git::LibraryRepo::open(&self.root)?)?;
        drop(lock);
        if changed { self.reload_after_git()?; }
        Ok(changed)
    }

    fn reload_after_git(&mut self) -> Result<()> {
        self.parsed.clear();
        self.loaded.borrow_mut().clear(); self.loaded_titles.borrow_mut().clear();
        // Reload both indexes before a caller refreshes its editors.
        let _lock = self.begin_write()?;
        Ok(())
    }
}

pub(super) fn rewrite_asset_sources(blocks: &mut [crate::model::Block], paths: &HashMap<String, String>, drawings: &HashMap<String, String>) {
    use crate::model::BlockKind;
    for block in blocks {
        match &mut block.kind {
            BlockKind::Image { src, .. } => if let Some(path) = paths.get(src) { *src = path.clone(); },
            BlockKind::Drawing(d) => for src in [&mut d.source, &mut d.preview] {
                if let Some(path) = drawings.get(src) { *src = path.clone(); }
            },
            BlockKind::File(file) => if let Some(path) = paths.get(&file.src) { file.src = path.clone(); },
            BlockKind::Table(table) => for cell in table.rows.iter_mut().flatten() { rewrite_asset_sources(&mut cell.blocks, paths, drawings); },
            _ => {},
        }
        rewrite_asset_text(&mut block.text, paths);
        rewrite_asset_sources(&mut block.children, paths, drawings);
    }
}

fn rewrite_asset_text(text: &mut crate::model::RichText, paths: &HashMap<String, String>) {
    use crate::model::InlineKind;
    for run in &mut text.runs {
        if let Some(inline) = &mut run.marks.inline && let InlineKind::File(file) = &inline.kind && let Some(path) = paths.get(&file.src) {
            let mut file = file.clone(); file.src = path.clone(); *inline = crate::docxml::to_inline(InlineKind::File(file));
        }
        if let Some(link) = &mut run.marks.link && let Some(path) = paths.get(link) {
            let target = link.split(['#', '?']).next().unwrap_or_default();
            *link = format!("{}{}", crate::markdown::asset_link_target(path), &link[target.len()..]);
        }
    }
}

pub(super) fn git_commit_name(name: &str) -> Option<&str> { name.strip_prefix("git:")?.split_once('-').map(|(_, id)| id) }
pub(super) fn version_ms(name: &str) -> u64 { crate::versions::stamp(name.strip_prefix("git:").unwrap_or(name)).unwrap_or(0) }
