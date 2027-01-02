use super::*;
use crate::{model::{Document, RichText}, store::Store};

struct Library(PathBuf);
impl Library {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("otter-git-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap(); Self(path)
    }
    fn store(&self) -> Store { Store::open_at(self.0.clone()).unwrap() }
    fn git(&self) -> LibraryRepo { LibraryRepo::open(&self.0).unwrap() }
}
impl Drop for Library { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
fn doc(title: &str) -> Document { Document { title: RichText::plain(title), ..Default::default() } }
fn configure(repo: &LibraryRepo, remote: &Path) {
    repo.configure(&Config { name: "Test".into(), email: "test@example.invalid".into(), remote: remote.to_string_lossy().into_owned(), ..Default::default() }).unwrap();
}

#[test]
fn opening_a_library_initializes_local_git_and_its_rules() {
    let lib = Library::new();
    std::fs::write(lib.0.join(".gitignore"), "/private.txt").unwrap();
    std::fs::write(lib.0.join(".gitattributes"), "*.txt text").unwrap();
    let store = Store::open_library_at(lib.0.clone()).unwrap();
    assert!(store.git_enabled() && store.warnings.is_empty());
    let repo = lib.git();
    assert_eq!(repo.config().unwrap().branch, "main");
    assert!(repo.repo.head().is_err() && repo.repo.remotes().unwrap().is_empty() && repo.repo.index().unwrap().is_empty());
    assert!(std::fs::read_to_string(lib.0.join(".gitattributes")).unwrap().starts_with("*.txt text\n"));
    for path in ["Images/test.png", "Files/dir/file.bin", "Drawings/test.excalidraw"] {
        assert_eq!(repo.repo.get_attr(Path::new(path), "filter", git2::AttrCheckFlags::empty()).unwrap(), Some("lfs"));
    }
    for path in ["private.txt", ".otter/format.json", ".otter/.lock", ".otter/history/old.xml", ".otter/trash/old.xml", ".otter/remote-images/cache.part"] {
        assert!(repo.repo.status_should_ignore(Path::new(path)).unwrap(), "{path}");
    }
    for path in [MANIFEST, "Notes/current.xml", "Images/current.png"] {
        assert!(!repo.repo.status_should_ignore(Path::new(path)).unwrap(), "{path}");
    }
}

#[test]
fn opening_a_library_leaves_existing_repositories_in_place() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    repo.repo.set_head("refs/heads/custom").unwrap();
    let commit = repo.commit("existing history").unwrap().unwrap();
    std::fs::write(lib.0.join(".gitignore"), "/local-only\n").unwrap();
    let config = std::fs::read(repo.repo.path().join("config")).unwrap();
    assert!(Store::open_library_at(lib.0.clone()).unwrap().git_enabled());
    assert_eq!(std::fs::read(repo.repo.path().join("config")).unwrap(), config);
    assert_eq!(std::fs::read(lib.0.join(".gitignore")).unwrap(), b"/local-only\n");
    assert_eq!(repo.config().unwrap().branch, "custom");
    assert_eq!(repo.repo.head().unwrap().target().unwrap().to_string(), commit);

    let nested = lib.0.join("nested");
    let mut nested_store = Store::open_library_at(nested.clone()).unwrap();
    assert!(!nested_store.git_enabled());
    assert!(!nested.join(".git").exists() && !nested.join(".gitattributes").exists() && !nested.join(".gitignore").exists());
    nested_store.create_from(&doc("Still usable")).unwrap();
}

#[test]
fn opening_a_library_retries_git_after_a_rule_file_error() {
    let lib = Library::new();
    let blocked = lib.0.join(".gitignore"); std::fs::create_dir(&blocked).unwrap();
    let mut store = Store::open_library_at(lib.0.clone()).unwrap();
    assert!(!store.git_enabled() && !store.warnings.is_empty());
    let id = store.create_from(&doc("Keep this note")).unwrap();
    drop(store); std::fs::remove_dir(&blocked).unwrap();
    let store = Store::open_library_at(lib.0.clone()).unwrap();
    assert!(store.git_enabled() && store.warnings.is_empty());
    assert_eq!(store.load(&id).unwrap().title.text, "Keep this note");
}

#[test]
fn failed_commit_keeps_head_and_index_for_retry() {
    for lock in ["index.lock", "refs/heads/main.lock"] {
        let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
        let mut note = doc("Note");
        note.blocks = vec![crate::model::Block::text("version A")];
        let id = store.create_from(&note).unwrap();
        let repo = lib.git(); configure(&repo, &Library::new().0);
        let head = repo.commit("initial").unwrap().unwrap();
        let indexed = repo.index_tree().unwrap().id();
        note.blocks = vec![crate::model::Block::text("version B")];
        store.save(&id, &note).unwrap();
        let lock = repo.repo.path().join(lock);
        std::fs::write(&lock, "locked").unwrap();
        assert!(store.git_commit("next").is_err());
        std::fs::remove_file(lock).unwrap();
        assert_eq!(repo.repo.head().unwrap().target().unwrap().to_string(), head);
        assert_eq!(repo.index_tree().unwrap().id(), indexed);
        assert_eq!(store.load(&id).unwrap().plain_text(), "version B");
        let retry = store.git_commit("retry").unwrap().unwrap();
        assert!(repo.revision(&retry, &id).unwrap().contains("version B"));
        assert!(repo.status().unwrap().changes.is_empty());
    }
}

#[test]
fn reviewed_commit_rejects_changed_index_head_or_all_files_without_redeciding_scope() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let a = store.create_from(&doc("A")).unwrap(); let b = store.create_from(&doc("B")).unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0); repo.commit("base").unwrap();
    let head = repo.head_oid();
    let (pa, pb) = (format!("Notes/{a}.xml"), format!("Notes/{b}.xml"));
    for path in [&pa, &pb] { std::fs::write(lib.0.join(path), "<p>changed</p>").unwrap(); }
    let all = repo.status().unwrap().commit_plan().unwrap();
    store.git_stage(&pa, true).unwrap();
    let staged = repo.status().unwrap().commit_plan().unwrap();
    let mut peer = store.tree_writer();
    let mut restored = BTreeSet::new();
    assert!(store.git_commit_reviewed("all", all.clone(), &mut restored).is_err());
    peer.git_stage_all(false).unwrap();
    assert!(store.git_commit_reviewed("A", staged.clone(), &mut restored).is_err());
    peer.git_stage(&pb, true).unwrap();
    assert!(store.git_commit_reviewed("A", staged.clone(), &mut restored).is_err());
    assert_eq!(repo.head_oid(), head);
    assert!(repo.status().unwrap().visible_changes().any(|c| c.path == pb && c.staged));
    peer.git_stage_all(false).unwrap();
    std::fs::write(lib.0.join(&pb), "<p>later</p>").unwrap();
    assert!(store.git_commit_reviewed("all", all, &mut restored).is_err());
    peer.git_stage(&pa, true).unwrap();
    let committed = store.git_commit_reviewed("A", staged.clone(), &mut restored).unwrap().unwrap();
    assert!(repo.revision(&committed, &a).unwrap().contains("changed"));
    assert!(!repo.revision(&committed, &b).unwrap().contains("later"));
    assert!(store.git_commit_reviewed("old HEAD", staged, &mut restored).is_err());
    assert!(restored.is_empty());
}

#[test]
fn single_path_staging_does_not_read_or_cache_other_assets() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("A")).unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0); repo.commit("base").unwrap();
    let path = format!("Notes/{id}.xml");
    std::fs::write(lib.0.join(&path), "<p>changed</p>").unwrap();
    let dir = lib.0.join("Files"); std::fs::create_dir_all(&dir).unwrap();
    let bytes = b"unrelated attachment";
    std::fs::write(dir.join("other.bin"), bytes).unwrap();
    let lfs = lfs::Lfs::new(repo.repo.path());
    let pointer = Pointer::of(bytes);
    store.git_stage(&path, true).unwrap();
    assert!(lfs.read(&pointer).is_err());
    std::fs::write(dir.join("missing.bin"), Pointer::of(b"not here").text()).unwrap();
    store.git_stage("Files/other.bin", true).unwrap();
    assert_eq!(lfs.read(&pointer).unwrap(), bytes);
    assert!(store.git_stage("Files/missing.bin", true).is_err());
    assert!(store.git_commit("incomplete").is_err());
}

#[test]
fn staged_commits_keep_the_snapshot_and_leave_other_changes_uncommitted() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let first = store.create_from(&doc("First")).unwrap(); let second = store.create_from(&doc("Second")).unwrap();
    let a = format!("Notes/{first}.xml"); let b = format!("Notes/{second}.xml");
    let repo = lib.git(); configure(&repo, &Library::new().0); repo.commit("initial").unwrap();
    let original = std::fs::read_to_string(lib.0.join(&a)).unwrap();
    let staged = original.replace("First", "Staged");
    std::fs::write(lib.0.join(&a), &staged).unwrap(); store.git_stage(&a, true).unwrap();
    assert!(repo.status().unwrap().changes.iter().any(|c| c.path == a && c.staged && !c.unstaged));
    std::fs::write(lib.0.join(&a), original.replace("First", "Later")).unwrap();
    let other = std::fs::read_to_string(lib.0.join(&b)).unwrap().replace("Second", "Unstaged");
    std::fs::write(lib.0.join(&b), &other).unwrap();
    assert!(repo.status().unwrap().changes.iter().any(|c| c.path == a && c.staged && c.unstaged));
    let commit = store.git_commit("selected").unwrap().unwrap();
    assert_eq!(repo.revision(&commit, &first).unwrap(), staged);
    assert!(repo.revision(&commit, &second).unwrap().contains("Second"));
    assert_eq!(repo.status().unwrap().changes.len(), 2);
    store.git_discard(&a).unwrap();
    assert_eq!(std::fs::read_to_string(lib.0.join(&a)).unwrap(), staged);
    assert_eq!(std::fs::read_to_string(lib.0.join(&b)).unwrap(), other);
    store.git_stage(&b, true).unwrap(); store.git_stage(&b, false).unwrap();
    assert!(repo.status().unwrap().changes.iter().all(|c| !c.staged));
    // A staged change still exists when the worktree has been put back to HEAD.
    store.git_stage(&b, true).unwrap();
    let head = repo.repo.head().unwrap().peel_to_commit().unwrap().id().to_string();
    std::fs::write(lib.0.join(&b), repo.revision(&head, &second).unwrap()).unwrap();
    assert!(repo.status().unwrap().changes.iter().any(|c| c.path == b && c.staged && c.unstaged));
    store.git_discard(&b).unwrap();
    assert_eq!(std::fs::read_to_string(lib.0.join(&b)).unwrap(), other);
    assert!(repo.status().unwrap().changes.iter().any(|c| c.path == b && c.staged && !c.unstaged));
}

#[test]
fn blank_line_changes_are_hidden_and_restored_without_creating_a_commit() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("First")).unwrap(); let path = format!("Notes/{id}.xml");
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let initial = repo.commit("initial").unwrap().unwrap();
    let file = lib.0.join(&path);
    let original = std::fs::read_to_string(&file).unwrap();
    let with_blank_lines = format!("\n \t\r\n{original}");
    std::fs::write(&file, &with_blank_lines).unwrap();
    let status = repo.status().unwrap();
    assert_eq!(status.changes.len(), 1);
    assert!(status.visible_changes().next().is_none());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), with_blank_lines, "Status must be read-only");
    assert!(store.git_commit(" ").is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), with_blank_lines);
    store.git_stage(&path, true).unwrap();
    std::fs::write(&file, format!("\n{with_blank_lines}")).unwrap();
    let status = repo.status().unwrap();
    assert!(status.changes[0].staged && status.changes[0].unstaged && status.changes[0].auto_restore);
    assert_eq!(store.git_commit("blank only").unwrap(), None);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    let status = repo.status().unwrap();
    assert_eq!(status.head.as_deref(), Some(initial.as_str()));
    assert!(status.changes.is_empty());
}

#[test]
fn code_blank_lines_stay_visible_and_are_committed() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let note = crate::docxml::parse("<title>Code</title><pre lang=\"text\"><code>alpha\nbeta</code></pre>").unwrap();
    let id = store.create_from(&note).unwrap();
    let path = format!("Notes/{id}.xml");
    let repo = lib.git(); configure(&repo, &Library::new().0); repo.commit("initial").unwrap();
    for (staged, code) in [(false, "alpha\n\nbeta"), (true, "alpha\n\n\nbeta")] {
        let mut edited = store.load_for_edit(&id, false).unwrap();
        edited.blocks[0].text.text = code.into();
        store.save(&id, &edited).unwrap();
        if staged { store.git_stage(&path, true).unwrap(); }
        let preview = repo.change_preview(&path).unwrap();
        let lines = preview.source.map(|s| s.lines().unwrap()).unwrap_or(preview.lines);
        assert!(lines.iter().any(|line| line.kind == crate::diff::Kind::Added && line.content.is_empty()));
        assert_eq!(repo.status().unwrap().visible_changes().filter(|c| c.path.starts_with("Notes/")).count(), 1);
        let commit = store.git_commit("keep empty code lines").unwrap().unwrap();
        assert!(repo.revision(&commit, &id).unwrap().contains(code));
        assert_eq!(store.load(&id).unwrap().blocks[0].text.text, code);
    }
}

#[test]
fn xml_source_only_changes_are_hidden_and_restored_on_commit() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let mut note = doc("First"); note.blocks = vec![crate::model::Block::text("Before")];
    let id = store.create_from(&note).unwrap(); let path = format!("Notes/{id}.xml");
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let initial = repo.commit("initial").unwrap().unwrap();
    let file = lib.0.join(&path);
    let original = std::fs::read_to_string(&file).unwrap();
    let with_paragraph = format!("{original}<p></p>\n");
    for staged in [false, true] {
        std::fs::write(&file, &with_paragraph).unwrap();
        let preview = repo.change_preview(&path).unwrap();
        assert!(preview.formatted.unwrap().into_rows().next().is_none());
        assert!(preview.source.unwrap().lines().unwrap().iter().any(|r| r.content == "<p></p>"));
        if staged {
            store.git_stage(&path, true).unwrap();
            std::fs::write(&file, format!("{original}<p/>\n")).unwrap();
        }
        let status = repo.status().unwrap();
        assert_eq!(status.changes.len(), 1);
        assert!(status.visible_changes().next().is_none());
        let mut restored = BTreeSet::new();
        assert_eq!(store.git_commit_restoring("source only", &mut restored).unwrap(), None);
        assert_eq!(restored, BTreeSet::from([path.clone()]));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
        let status = repo.status().unwrap();
        assert_eq!(status.head.as_deref(), Some(initial.as_str()));
        assert!(status.changes.is_empty());
    }

    // Commit the staged snapshot only, leaving later edits in the worktree.
    std::fs::write(&file, &with_paragraph).unwrap(); store.git_stage(&path, true).unwrap();
    let styled = with_paragraph.replace("Before", "<b>Before</b>");
    std::fs::write(&file, &styled).unwrap();
    assert_eq!(repo.status().unwrap().visible_changes().count(), 1);
    assert_eq!(store.git_commit("source only staged").unwrap(), None);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), styled);
    let status = repo.status().unwrap();
    assert!(!status.changes[0].staged && status.changes[0].unstaged);
    let commit = store.git_commit("style").unwrap().unwrap();
    assert_eq!(repo.revision(&commit, &id).unwrap(), styled);

    let other = store.create_from(&doc("Other")).unwrap();
    store.git_commit("second note").unwrap().unwrap();
    let other_path = format!("Notes/{other}.xml"); let other_file = lib.0.join(&other_path);
    let other_original = std::fs::read_to_string(&other_file).unwrap();
    std::fs::write(&other_file, format!("{other_original}<p></p>\n")).unwrap();
    store.git_stage(&other_path, true).unwrap();
    let with_icon = styled.replace("<title>", "<title icon=\"📌\">");
    assert_ne!(with_icon, styled);
    std::fs::write(&file, &with_icon).unwrap();
    let status = repo.status().unwrap();
    assert_eq!(status.visible_changes().map(|change| change.path.as_str()).collect::<Vec<_>>(), [path.as_str()]);
    let commit = store.git_commit("icon and source only").unwrap().unwrap();
    assert_eq!(repo.revision(&commit, &id).unwrap(), with_icon);
    assert_eq!(repo.revision(&commit, &other).unwrap(), other_original);
    assert_eq!(std::fs::read_to_string(&other_file).unwrap(), other_original);
    assert!(repo.status().unwrap().changes.is_empty());

    std::fs::write(&other_file, format!("{other_original}<p></p>\n")).unwrap();
    std::fs::write(&file, &styled).unwrap(); store.git_stage(&path, true).unwrap();
    let commit = store.git_commit("staged icon and unstaged source only").unwrap().unwrap();
    assert_eq!(repo.revision(&commit, &id).unwrap(), styled);
    assert_eq!(std::fs::read_to_string(&other_file).unwrap(), other_original);
    assert!(repo.status().unwrap().changes.is_empty());
}

#[test]
fn commits_include_substantive_changes_and_restore_only_blank_line_files() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let clean = store.create_from(&doc("Clean")).unwrap();
    let mixed = store.create_from(&doc("Mixed")).unwrap();
    let clean_path = format!("Notes/{clean}.xml"); let mixed_path = format!("Notes/{mixed}.xml");
    let clean_file = lib.0.join(&clean_path); let mixed_file = lib.0.join(&mixed_path);
    let repo = lib.git(); configure(&repo, &Library::new().0); repo.commit("initial").unwrap();
    let original = std::fs::read_to_string(&clean_file).unwrap();
    let blank = format!("\n{original}");
    let updated = format!("\n{}", std::fs::read_to_string(&mixed_file).unwrap().replace("Mixed", "Updated"));
    std::fs::write(&clean_file, &blank).unwrap(); store.git_stage(&clean_path, true).unwrap();
    std::fs::write(&mixed_file, &updated).unwrap();
    let status = repo.status().unwrap();
    let visible: Vec<_> = status.visible_changes().map(|c| c.path.as_str()).collect();
    assert_eq!(visible, [mixed_path.as_str()]);
    let commit = store.git_commit("text and blank lines").unwrap().unwrap();
    assert_eq!(repo.revision(&commit, &clean).unwrap(), original);
    assert_eq!(std::fs::read_to_string(&clean_file).unwrap(), original);
    assert_eq!(repo.revision(&commit, &mixed).unwrap(), updated);

    let staged = updated.replace("Updated", "Staged");
    let later = staged.replace("Staged", "Later");
    std::fs::write(&mixed_file, &staged).unwrap(); store.git_stage(&mixed_path, true).unwrap();
    std::fs::write(&clean_file, &blank).unwrap(); store.git_stage(&clean_path, true).unwrap();
    std::fs::write(&mixed_file, &later).unwrap();
    let commit = store.git_commit("staged edits").unwrap().unwrap();
    assert_eq!(repo.revision(&commit, &clean).unwrap(), original);
    assert_eq!(std::fs::read_to_string(&clean_file).unwrap(), original);
    assert_eq!(repo.revision(&commit, &mixed).unwrap(), staged);
    assert_eq!(std::fs::read_to_string(&mixed_file).unwrap(), later);
    assert_eq!(repo.status().unwrap().visible_changes().count(), 1);
}

#[test]
fn stage_all_and_unstage_all_preserve_working_files_and_lfs_snapshots() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("First")).unwrap(); let path = format!("Notes/{id}.xml");
    let repo = lib.git(); configure(&repo, &Library::new().0);
    store.git_stage_all(true).unwrap();
    assert!(repo.status().unwrap().changes.iter().all(|c| c.staged && !c.unstaged));
    store.git_stage_all(false).unwrap();
    assert!(repo.status().unwrap().changes.iter().all(|c| !c.staged && c.unstaged));
    assert!(repo.repo.head().is_err());
    repo.commit("initial").unwrap();
    let original = std::fs::read_to_string(lib.0.join(&path)).unwrap();
    let updated = original.replace("First", "Updated");
    std::fs::write(lib.0.join(&path), &updated).unwrap();
    std::fs::create_dir_all(lib.0.join("Files")).unwrap();
    std::fs::write(lib.0.join("Files/test.bin"), b"staged asset").unwrap();
    std::fs::write(lib.0.join("unmanaged.txt"), "keep private").unwrap();
    let added = store.create_from(&doc("Added")).unwrap();
    store.git_stage_all(true).unwrap();
    let changes = repo.status().unwrap().changes;
    assert!(changes.iter().any(|c| c.path == MANIFEST));
    assert!(changes.iter().all(|c| c.staged && !c.unstaged));
    store.git_stage_all(false).unwrap();
    assert!(repo.status().unwrap().changes.iter().all(|c| !c.staged && c.unstaged));
    assert_eq!(std::fs::read_to_string(lib.0.join(&path)).unwrap(), updated);
    assert_eq!(std::fs::read(lib.0.join("Files/test.bin")).unwrap(), b"staged asset");
    store.git_stage_all(true).unwrap();
    std::fs::write(lib.0.join(&path), original.replace("First", "Later")).unwrap();
    std::fs::write(lib.0.join("Files/test.bin"), b"later asset").unwrap();
    let commit = store.git_commit("all staged").unwrap().unwrap();
    assert_eq!(repo.revision(&commit, &id).unwrap(), updated);
    assert!(repo.revision(&commit, &added).unwrap().contains("Added"));
    let tree = repo.repo.find_commit(Oid::from_str(&commit).unwrap()).unwrap().tree().unwrap();
    assert!(tree.get_name("unmanaged.txt").is_none());
    let blob = repo.repo.find_blob(tree.get_path(Path::new("Files/test.bin")).unwrap().id()).unwrap();
    let pointer = Pointer::parse(blob.content()).unwrap().unwrap();
    assert_eq!(lfs::Lfs::new(repo.repo.path()).read(&pointer).unwrap(), b"staged asset");
    std::fs::remove_file(lib.0.join("Files/test.bin")).unwrap();
    store.git_stage_all(true).unwrap();
    assert!(repo.status().unwrap().changes.iter().any(|c| c.path == "Files/test.bin" && c.kind == 'D' && c.staged && !c.unstaged));
    store.git_stage_all(false).unwrap();
    assert!(repo.status().unwrap().changes.iter().all(|c| !c.staged && c.unstaged));
    assert!(!lib.0.join("Files/test.bin").exists());
}

#[test]
fn discard_restores_deleted_files_and_removes_new_notes_without_broken_metadata() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("Keep")).unwrap(); let path = format!("Notes/{id}.xml");
    let repo = lib.git(); configure(&repo, &Library::new().0); repo.commit("initial").unwrap();
    let original = std::fs::read(lib.0.join(&path)).unwrap();
    std::fs::remove_file(lib.0.join(&path)).unwrap();
    assert!(repo.status().unwrap().changes.iter().any(|c| c.path == path && c.kind == 'D'));
    store.git_discard(&path).unwrap();
    assert_eq!(std::fs::read(lib.0.join(&path)).unwrap(), original);
    let added = store.create_from(&doc("Remove")).unwrap(); let new_path = format!("Notes/{added}.xml");
    assert!(store.git_discard(MANIFEST).is_err(), "Restoring metadata must not orphan a new note that the scanner would re-adopt");
    store.git_discard(&new_path).unwrap();
    assert!(!lib.0.join(&new_path).exists());
    assert!(!store.list().iter().any(|e| e.id == added));
    assert!(store.list().iter().any(|e| e.id == id));
    std::fs::write(lib.0.join("unmanaged.txt"), "keep").unwrap();
    for path in ["../outside", ".git/config", "unmanaged.txt"] {
        assert!(store.git_discard(path).is_err()); assert!(store.git_stage(path, true).is_err());
    }
    assert_eq!(std::fs::read_to_string(lib.0.join("unmanaged.txt")).unwrap(), "keep");
}

fn discard_plan(repo: &LibraryRepo, path: &str) -> std::sync::Arc<DiscardPlan> {
    let status = repo.status_cached(&mut StatusCache::default()).unwrap();
    status.changes.into_iter().find(|c| c.path == path).unwrap().discard.unwrap()
}

#[test]
fn reviewed_discard_rejects_edits_flushed_after_review_and_index_only_changes() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("Keep")).unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0); repo.commit("base").unwrap();
    let path = format!("Notes/{id}.xml"); let file = lib.0.join(&path);
    let mut peer = store.tree_writer();
    let mut note = doc("Keep"); note.blocks = vec![crate::model::Block::text("reviewed")];
    store.save(&id, &note).unwrap();
    let plan = discard_plan(&repo, &path);
    note.blocks = vec![crate::model::Block::text("flushed from another window")];
    peer.save(&id, &note).unwrap();
    let later = std::fs::read(&file).unwrap();
    assert!(store.git_discard_reviewed(&plan).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), later);

    let plan = discard_plan(&repo, &path);
    std::fs::write(&file, "<p>later staged snapshot</p>").unwrap();
    peer.git_stage(&path, true).unwrap();
    std::fs::write(&file, &later).unwrap();
    let index = repo.index_tree().unwrap().id();
    assert!(store.git_discard_reviewed(&plan).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), later);
    assert_eq!(repo.index_tree().unwrap().id(), index);
    // An unrelated edit does not change what this discard will restore.
    let fresh = discard_plan(&repo, &path);
    peer.create_from(&doc("Other")).unwrap();
    store.git_discard_reviewed(&fresh).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "<p>later staged snapshot</p>");
    assert_eq!(repo.index_tree().unwrap().id(), index);
}

#[test]
fn reviewed_discard_pins_deletions_and_new_note_metadata() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("Keep")).unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0); repo.commit("base").unwrap();
    let path = format!("Notes/{id}.xml"); let file = lib.0.join(&path);
    std::fs::remove_file(&file).unwrap();
    let removed = discard_plan(&repo, &path);
    std::fs::write(&file, "<p>recreated</p>").unwrap();
    assert!(store.git_discard_reviewed(&removed).is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "<p>recreated</p>");
    let edited = discard_plan(&repo, &path);
    std::fs::remove_file(&file).unwrap();
    assert!(store.git_discard_reviewed(&edited).is_err());
    assert!(!file.exists());
    store.git_discard_reviewed(&discard_plan(&repo, &path)).unwrap();
    assert!(file.is_file());

    let new = store.create_from(&doc("New")).unwrap(); let path = format!("Notes/{new}.xml");
    let plan = discard_plan(&repo, &path);
    store.rename(&new, "Renamed").unwrap();
    let metadata = std::fs::read(lib.0.join(MANIFEST)).unwrap();
    assert!(store.git_discard_reviewed(&plan).is_err());
    assert_eq!(std::fs::read(lib.0.join(MANIFEST)).unwrap(), metadata);
    assert!(lib.0.join(&path).is_file());
    store.git_discard_reviewed(&discard_plan(&repo, &path)).unwrap();
    assert!(!lib.0.join(&path).exists());
}

#[test]
fn reviewed_discard_pins_lfs_content_and_placeholder_state() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let path = "Files/a.bin"; let file = lib.0.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"initial").unwrap(); repo.commit("base").unwrap();
    std::fs::write(&file, b"staged").unwrap(); store.git_stage(path, true).unwrap();
    std::fs::write(&file, b"edited").unwrap();
    let plan = discard_plan(&repo, path);
    std::fs::write(&file, b"latest").unwrap();
    assert!(store.git_discard_reviewed(&plan).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"latest");
    let pointer = lfs::Lfs::new(repo.repo.path()).store(b"edited").unwrap();
    std::fs::write(&file, pointer.text()).unwrap();
    assert!(store.git_discard_reviewed(&plan).is_err());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), pointer.text());
    store.git_discard_reviewed(&discard_plan(&repo, path)).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"staged");
    let new = "Files/new.bin"; let file = lib.0.join(new);
    std::fs::write(&file, b"untracked").unwrap();
    let plan = discard_plan(&repo, new);
    std::fs::write(&file, b"keep").unwrap();
    assert!(store.git_discard_reviewed(&plan).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"keep");
}

#[test]
fn external_staged_and_committed_files_are_not_library_deletions() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0); repo.commit("base").unwrap();
    let paths = ["README.md", "Notes/unlisted.xml", "Notes/00000000-0000-4000-8000-000000000001.xml", "Files/.hidden"];
    let mut index = repo.repo.index().unwrap();
    for path in paths {
        let file = lib.0.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "external snapshot").unwrap();
        index.add_path(Path::new(path)).unwrap();
        std::fs::write(&file, "later work").unwrap();
    }
    index.write().unwrap();
    let tree = repo.repo.find_tree(index.write_tree().unwrap()).unwrap();
    for committed in [false, true] {
        if committed {
            let author = Signature::now("Test", "test@example.invalid").unwrap();
            let parent = repo.repo.head().unwrap().peel_to_commit().unwrap();
            repo.repo.commit(Some("HEAD"), &author, &author, "external commit", &tree, &[&parent]).unwrap();
        }
        let head = repo.head_oid();
        assert!(repo.status().unwrap().changes.is_empty());
        for path in paths {
            assert!(repo.change_preview(path).is_err());
            assert!(repo.discard(path).is_err());
            assert!(store.git_discard(path).is_err());
            assert!(store.git_stage(path, true).is_err());
            assert!(store.git_stage(path, false).is_err());
            assert_eq!(std::fs::read_to_string(lib.0.join(path)).unwrap(), "later work");
        }
        assert!(store.git_stage_all(true).is_err());
        assert!(store.git_stage_all(false).is_err());
        assert!(store.git_commit("do not drop external files").is_err());
        assert_eq!(repo.index_tree().unwrap().id(), tree.id());
        assert_eq!(repo.head_oid(), head);
    }
    // An external client has staged removals but left working copies in place.
    for path in paths { index.remove_path(Path::new(path)).unwrap(); }
    index.write().unwrap();
    let removed = repo.index_tree().unwrap().id();
    let head = repo.head_oid();
    store.create_from(&doc("A visible edit")).unwrap();
    let status = repo.status().unwrap();
    assert!(status.changes.iter().all(|c| !paths.contains(&c.path.as_str())));
    assert!(store.git_commit_reviewed("only my note", status.commit_plan().unwrap(), &mut BTreeSet::new()).is_err());
    assert!(store.git_stage_all(false).is_err());
    assert_eq!(repo.head_oid(), head);
    assert_eq!(repo.index_tree().unwrap().id(), removed);
}

#[test]
fn an_index_only_xml_body_never_listed_in_a_manifest_is_not_a_purged_note() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0); repo.commit("base").unwrap();
    let path = "Notes/00000000-0000-4000-8000-000000000001.xml";
    let file = lib.0.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "external snapshot").unwrap();
    let mut index = repo.repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap(); index.write().unwrap();
    let staged = repo.index_tree().unwrap().id();
    std::fs::remove_file(&file).unwrap();
    assert!(repo.status().unwrap().changes.is_empty());
    assert!(repo.change_preview(path).is_err());
    assert!(repo.discard(path).is_err());
    assert!(!file.exists());
    for on in [false, true] {
        assert!(store.git_stage(path, on).is_err());
        assert!(store.git_stage_all(on).is_err());
    }
    assert_eq!(repo.index_tree().unwrap().id(), staged);
}

#[test]
fn staging_assets_uses_lfs_and_incomplete_staged_libraries_do_not_commit() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("First")).unwrap(); let path = format!("Notes/{id}.xml");
    let repo = lib.git(); configure(&repo, &Library::new().0);
    repo.stage(&path).unwrap();
    assert!(store.git_commit("incomplete").is_err()); assert!(repo.repo.head().is_err());
    repo.unstage(&path).unwrap();
    assert!(repo.status().unwrap().changes.iter().all(|c| !c.staged));
    repo.commit("initial").unwrap();
    std::fs::create_dir_all(lib.0.join("Files")).unwrap();
    std::fs::write(lib.0.join("Files/test.bin"), b"original image").unwrap();
    repo.stage("Files/test.bin").unwrap();
    std::fs::write(lib.0.join("Files/test.bin"), b"later image").unwrap();
    store.git_discard("Files/test.bin").unwrap();
    assert_eq!(std::fs::read(lib.0.join("Files/test.bin")).unwrap(), b"original image");
    let commit = store.git_commit("asset").unwrap().unwrap();
    let tree = repo.repo.find_commit(Oid::from_str(&commit).unwrap()).unwrap().tree().unwrap();
    let blob = repo.repo.find_blob(tree.get_path(Path::new("Files/test.bin")).unwrap().id()).unwrap();
    assert!(Pointer::parse(blob.content()).unwrap().is_some());
    std::fs::write(lib.0.join("Files/new.bin"), b"new").unwrap();
    store.git_discard("Files/new.bin").unwrap(); assert!(!lib.0.join("Files/new.bin").exists());
}

#[test]
fn full_commits_reject_missing_bodies_before_updating_head_or_index() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("First")).unwrap();
    let body = store.file_path(&id).unwrap(); let original = std::fs::read(&body).unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    repo.commit("initial").unwrap();
    let (head, index) = (repo.head_oid(), repo.index_tree().unwrap().id());
    std::fs::remove_file(&body).unwrap();
    assert!(repo.commit("missing body").is_err());
    assert!(store.git_commit("missing body").is_err());
    assert_eq!((repo.head_oid(), repo.index_tree().unwrap().id()), (head, index));
    std::fs::write(&body, original).unwrap();
    assert!(store.git_commit("restored body").unwrap().is_none());
}

#[test]
fn referenced_attachments_with_backup_and_temp_extensions_are_committable() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("Attachments")).unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    repo.commit("initial").unwrap();
    let assets: Vec<_> = ["backup.bak", "draft.tmp"].into_iter().map(|name| {
        let input = lib.0.join(name); std::fs::write(&input, name).unwrap();
        crate::store::copy_attachment(&lib.0, &id, &input).unwrap()
    }).collect();
    let mut note = doc("Attachments");
    note.blocks = assets.iter().map(|src| crate::model::Block::new(crate::model::BlockKind::File(crate::model::FileBlock {
        src_kind: "path".into(), src: src.clone(), name: Path::new(src).file_name().unwrap().to_string_lossy().into_owned(),
        view: crate::model::FileView::Card,
    }), RichText::default())).collect();
    store.save(&id, &note).unwrap();
    let status = repo.status().unwrap();
    for path in &assets {
        assert!(status.changes.iter().any(|change| &change.path == path));
        assert!(repo.change_preview(path).unwrap().binary);
        assert!(store.git_discard(path).unwrap_err().to_string().contains("仍在引用"));
        assert!(lib.0.join(path).is_file());
    }
    repo.commit("attach files").unwrap();
    let head = repo.repo.head().unwrap().peel_to_tree().unwrap();
    for path in &assets {
        let entry = head.get_path(Path::new(path)).unwrap();
        assert!(Pointer::parse(repo.repo.find_blob(entry.id()).unwrap().content()).unwrap().is_some());
    }
    std::fs::write(lib.0.join(&assets[1]), b"updated attachment").unwrap();
    let commit = repo.commit("attachment only").unwrap().unwrap();
    assert_eq!(repo.history(Some(&id), 3).unwrap()[0].id, commit);
}

#[test]
fn commit_and_push_requires_the_resources_referenced_by_staged_notes() {
    let server = Library::new(); let remote = Repository::init_bare(&server.0).unwrap();
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &server.0);
    let auth = Auth::default();
    let xml = store.create_from(&doc("XML")).unwrap();
    let second = store.create_from(&doc("Second note")).unwrap();
    let mut restored = BTreeSet::new();
    store.git_commit_and_push("initial", &auth, &mut restored).unwrap().sync.unwrap();
    let old_head = repo.head_oid();
    let xml_asset = &format!("Files/{xml}/XML attachment.bin");
    let second_asset = &format!("Files/{second}/Linked attachment.bin");
    std::fs::create_dir_all(lib.0.join("Files").join(&xml)).unwrap();
    std::fs::create_dir_all(lib.0.join("Files").join(&second)).unwrap();
    std::fs::write(lib.0.join(xml_asset), b"xml attachment").unwrap();
    std::fs::write(lib.0.join(second_asset), b"linked attachment").unwrap();
    let xml_doc = crate::docxml::parse(&format!("<title>XML</title><source path=\"{xml_asset}\" name=\"attachment.bin\"/>")).unwrap();
    store.save(&xml, &xml_doc).unwrap();
    std::fs::write(store.file_path(&second).unwrap(), format!("<title>Linked attachment</title><p><a href=\"{}#page=1\">attachment</a></p>", second_asset.replace(' ', "%20"))).unwrap();
    store.git_stage(&format!("Notes/{xml}.xml"), true).unwrap();
    store.git_stage(&format!("Notes/{second}.xml"), true).unwrap();
    let index = repo.index_tree().unwrap().id();
    let error = store.git_commit_and_push("incomplete", &auth, &mut restored).err().unwrap();
    assert!(error.to_string().contains("Files/"));
    assert_eq!(repo.index_tree().unwrap().id(), index);
    assert_eq!(repo.head_oid(), old_head);
    assert_eq!(remote.refname_to_id("refs/heads/main").unwrap(), old_head);
    store.git_stage(xml_asset, true).unwrap();
    assert!(store.git_commit("still incomplete").unwrap_err().to_string().contains(second_asset));
    store.git_stage(second_asset, true).unwrap();
    store.git_commit_and_push("complete", &auth, &mut restored).unwrap().sync.unwrap();
    let clone = Library::new(); LibraryRepo::clone_into(server.0.to_str().unwrap(), &clone.0, &auth).unwrap();
    assert_eq!(std::fs::read(clone.0.join(xml_asset)).unwrap(), b"xml attachment");
    assert_eq!(std::fs::read(clone.0.join(second_asset)).unwrap(), b"linked attachment");
    let mut cloned = clone.store();
    let version = format!("git:0-{}", repo.head_oid());
    let historic = cloned.version_copy_document(&second, &version).unwrap();
    let copy = cloned.create_from(&historic).unwrap();
    let note = cloned.load(&copy).unwrap();
    let source = &note.asset_sources()[0];
    assert!(source.starts_with(&format!("Files/{copy}/")) && source.ends_with("#page=1"));
    assert_eq!(std::fs::read(crate::store::linked_asset_path(&clone.0, source).unwrap()).unwrap(), b"linked attachment");
    std::fs::remove_file(lib.0.join(second_asset)).unwrap();
    store.git_stage(second_asset, true).unwrap();
    assert!(store.git_commit("delete referenced asset").unwrap_err().to_string().contains(second_asset));
}

#[test]
fn commits_reject_cross_document_assets_in_inline_files_and_links() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let source = store.create_from(&doc("Source")).unwrap();
    let xml = store.create_from(&doc("XML")).unwrap();
    let second = store.create_from(&doc("Second note")).unwrap();
    let asset = format!("Files/{source}/report.pdf");
    std::fs::create_dir_all(lib.0.join("Files").join(&source)).unwrap();
    std::fs::write(lib.0.join(&asset), b"report").unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    repo.commit("initial").unwrap();
    let xml_path = store.file_path(&xml).unwrap();
    let original = std::fs::read(&xml_path).unwrap();
    std::fs::write(&xml_path, format!("<title>XML</title><p><source path=\"{asset}\" name=\"report\"/></p>")).unwrap();
    assert!(repo.commit("shared xml asset").unwrap_err().to_string().contains("不属于该文档"));
    std::fs::write(&xml_path, original).unwrap();
    std::fs::write(store.file_path(&second).unwrap(), format!("<p><a href=\"%46iles/{source}/report.pdf\">report</a></p>")).unwrap();
    assert!(repo.commit("shared linked asset").unwrap_err().to_string().contains("不属于该文档"));

    let head = repo.repo.head().unwrap().peel_to_commit().unwrap();
    let tree = repo.repo.find_tree(repo.working_tree(false).unwrap()).unwrap();
    let signature = Signature::now("Test", "test@example.invalid").unwrap();
    let incoming = repo.repo.commit(None, &signature, &signature, "foreign reference", &tree, &[&head]).unwrap();
    let incoming = repo.repo.find_commit(incoming).unwrap();
    let error = repo.prepare_pull(repo.config().unwrap(), incoming, None, &Auth::default()).err().unwrap();
    assert!(error.to_string().contains("不属于该文档"));
    assert_eq!(repo.head_oid(), head.id());
}

#[test]
fn document_history_can_be_cancelled_between_unrelated_commits() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("Read")).unwrap();
    let other = store.create_from(&doc("Other")).unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let first = repo.commit("initial").unwrap().unwrap();
    for title in ["one", "two", "three"] {
        store.rename(&other, title).unwrap();
        repo.commit(title).unwrap().unwrap();
    }
    let checks = std::cell::Cell::new(0);
    let stopped = Store::git_versions_at(&lib.0, &id, || {
        checks.set(checks.get() + 1);
        checks.get() < 3
    }).unwrap();
    assert_eq!(checks.get(), 3);
    assert!(stopped.is_empty());
    let full = store.git_versions(&id).unwrap();
    assert_eq!(full.len(), 1);
    assert!(full[0].name.ends_with(&first));
}

#[test]
fn document_history_skips_permanent_deletion_but_keeps_older_revisions() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let id = store.create_from(&doc("Note")).unwrap();
    let created = repo.commit("created").unwrap().unwrap();
    store.delete(&id).unwrap();
    let trashed = repo.commit("trashed").unwrap().unwrap();
    store.permanently_delete(&id).unwrap();
    let purged = repo.commit("purged").unwrap().unwrap();
    assert!(repo.revision(&purged, &id).is_err());
    assert_eq!(repo.history(Some(&id), 80).unwrap().into_iter().map(|c| c.id).collect::<Vec<_>>(), [trashed, created]);
    assert_eq!(repo.history(None, 80).unwrap()[0].id, purged);
    let page = repo.history_page(&purged, 0, 2, || true).unwrap();
    let deleted = &page.entries[0];
    let path = format!("Notes/{id}.xml");
    let change = deleted.changes.iter().find(|c| c.path == path).unwrap();
    assert_eq!(change.kind, 'D');
    assert_eq!(change.document.as_ref().unwrap().title, "Note");
    let RevisionFile::Text { document: Some(old), .. } = repo.revision_file(deleted.range, &path, || true).unwrap() else { panic!() };
    assert_eq!(old.title.text, "Note");
    assert!(!lib.0.join(&path).exists());
}

#[test]
fn history_pages_pin_the_tip_and_compare_only_the_selected_commit() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    assert!(repo.history_tip().unwrap().is_none());
    let id = store.create_from(&doc("First")).unwrap();
    let path = format!("Notes/{id}.xml");
    let mut ids = vec![repo.commit("initial").unwrap().unwrap()];
    for i in 1..=5 {
        std::fs::write(lib.0.join(&path), format!("<title>First</title><p>Version {i}</p>")).unwrap();
        ids.push(repo.commit(&format!("save {i}")).unwrap().unwrap());
    }
    let page = repo.history_page(&ids[4], 0, 2, || true).unwrap();
    assert_eq!(page.entries[0].commit.id, ids[4]);
    assert_eq!(page.entries[1].commit.id, ids[3]);
    let range = page.entries[1].range;
    assert_eq!(range.parent_id().as_ref(), Some(&ids[2]));
    let diff = repo.range_preview_while(range, &path, || true).unwrap().formatted.unwrap();
    assert_eq!(diff.old.blocks[1].text.text, "Version 2");
    assert_eq!(diff.new.blocks[1].text.text, "Version 3");
    let RevisionFile::Text { source, .. } = repo.revision_file(range, &path, || true).unwrap() else { panic!() };
    assert!(source.contains("Version 3"));
    assert!(repo.history_page(&ids[4], 0, 2, || false).is_err());
    let second = repo.history_page(&ids[4], page.next.unwrap(), 2, || true).unwrap();
    assert_eq!(second.entries[0].commit.id, ids[2]);
    let last = repo.history_page(&ids[4], second.next.unwrap(), 2, || true).unwrap();
    assert_eq!(last.entries.len(), 1);
    assert!(last.next.is_none());
    assert!(last.entries[0].range.parent_id().is_none());
    assert!(last.entries[0].changes.iter().all(|c| c.kind == 'A'));
    assert!(repo.history_page(&ids[5], 4, 2, || true).unwrap().next.is_none());
    assert_eq!(repo.status().unwrap().head.as_ref(), Some(&ids[5]));
}

#[test]
fn history_visits_both_merge_parents_and_pages_past_two_hundred_commits() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let id = store.create_from(&doc("Original")).unwrap();
    let base = repo.commit("initial").unwrap().unwrap();
    let initial = repo.repo.find_commit(Oid::from_str(&base).unwrap()).unwrap();
    store.rename(&id, "New title").unwrap();
    repo.commit("rename").unwrap();
    let main = repo.repo.head().unwrap().peel_to_commit().unwrap();
    let author = Signature::now("Tester", "test@example.invalid").unwrap();
    let branch = repo.repo.commit(None, &author, &author, "other branch", &initial.tree().unwrap(), &[&initial]).unwrap();
    let tree = main.tree().unwrap();
    let mut tip = repo.repo.commit(None, &author, &author, "merge", &tree, &[&main, &repo.repo.find_commit(branch).unwrap()]).unwrap();
    let page = repo.history_page(&tip.to_string(), 0, 4, || true).unwrap();
    assert_eq!(page.entries.len(), 4);
    assert!(page.entries[0].changes.is_empty());
    assert_eq!(page.entries[0].range.parent_id(), Some(main.id().to_string()));
    assert!(page.entries.iter().any(|e| e.commit.id == branch.to_string()));
    for i in 0..200 {
        tip = repo.repo.commit(None, &author, &author, &format!("save {i}"), &tree, &[&repo.repo.find_commit(tip).unwrap()]).unwrap();
    }
    let last = repo.history_page(&tip.to_string(), 200, 20, || true).unwrap();
    assert_eq!(last.entries.len(), 4);
    assert_eq!(last.entries[0].commit.message, "merge");
    assert_eq!(last.entries[3].commit.id, base);
    assert!(last.next.is_none());
}

#[test]
fn commits_use_lfs_pointers_and_history_tracks_ids_across_moves() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("First")).unwrap();
    std::fs::create_dir_all(lib.0.join("Images")).unwrap();
    std::fs::write(lib.0.join("Images/picture.png"), b"picture bytes").unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let first = repo.commit("first").unwrap().unwrap();
    assert!(repo.status().unwrap().changes.is_empty());
    assert!(repo.commit("unchanged").unwrap().is_none());
    let tree = repo.repo.find_commit(Oid::from_str(&first).unwrap()).unwrap().tree().unwrap();
    let blob = repo.repo.find_blob(tree.get_path(Path::new("Images/picture.png")).unwrap().id()).unwrap();
    let pointer = Pointer::parse(blob.content()).unwrap().unwrap();
    assert_eq!(pointer.size, 13);
    assert_eq!(std::fs::read(lib.0.join("Images/picture.png")).unwrap(), b"picture bytes");
    let range = repo.history_page(&first, 0, 20, || true).unwrap().entries[0].range;
    std::fs::write(lib.0.join("Images/picture.png"), b"working copy").unwrap();
    let RevisionFile::Image(cached) = repo.revision_file(range, "Images/picture.png", || true).unwrap() else { panic!() };
    assert!(cached.starts_with(repo.root.join(".otter/git-preview")));
    assert_eq!(std::fs::read(cached).unwrap(), b"picture bytes");
    assert_eq!(std::fs::read(lib.0.join("Images/picture.png")).unwrap(), b"working copy");
    let folder = store.create_from_in(&doc("Moved"), None).unwrap(); store.set_parent(&id, Some(&folder)).unwrap();
    store.rename(&id, "Renamed").unwrap();
    repo.commit("moved").unwrap();
    assert_eq!(repo.history(Some(&id), 80).unwrap().len(), 2);
    assert!(repo.revision(&first, &id).unwrap().contains("First"));
    let on_disk = std::fs::read_to_string(lib.0.join(MANIFEST)).unwrap();
    assert!(on_disk.contains("Renamed"));
    assert!(on_disk.contains(&id));
}

#[test]
fn status_counts_commits_to_push_and_pull() {
    let server = Library::new(); let bare = Repository::init_bare(&server.0).unwrap();
    let first = Library::new(); let mut a = first.store(); a.enable_git().unwrap();
    let repo = first.git(); let auth = Auth::default();
    let counts = |repo: &LibraryRepo| { let status = repo.status().unwrap(); (status.ahead, status.behind) };
    repo.configure(&Config { name: "Test".into(), email: "test@example.invalid".into(), ..Default::default() }).unwrap();
    let id = a.create_from(&doc("Original")).unwrap();
    repo.commit("initial").unwrap();
    assert_eq!(counts(&repo), (0, 0));
    configure(&repo, &server.0);
    repo.fetch_status(&auth).unwrap();
    assert_eq!(counts(&repo), (1, 0));
    repo.push(&auth).unwrap();
    assert_eq!(counts(&repo), (0, 0));
    bare.set_head("refs/heads/main").unwrap();

    let second = Library::new(); let peer = LibraryRepo::clone_into(server.0.to_str().unwrap(), &second.0, &auth).unwrap();
    let mut b = second.store(); configure(&peer, &server.0);
    assert_eq!(counts(&peer), (0, 0));
    for name in ["Remote edit", "Another remote edit"] {
        a.rename(&id, name).unwrap();
        let mut edit = a.load(&id).unwrap();
        edit.blocks.push(crate::model::Block::text(name));
        a.save(&id, &edit).unwrap();
        repo.commit(name).unwrap();
    }
    assert_eq!(counts(&repo), (2, 0));
    repo.push(&auth).unwrap();
    let original = peer.head_oid();
    let mut status = peer.status().unwrap();
    status.update_commit_counts(peer.refresh_commit_counts(&server.0.to_string_lossy(), &auth).unwrap());
    assert_eq!((status.ahead, status.behind), (0, 2));
    let pending = status.remote_diff.unwrap();
    assert_eq!((pending.range.commits, pending.range.pulled), (2, false));
    let path = format!("Notes/{id}.xml");
    let note = pending.changes.iter().find(|c| c.path == path).unwrap();
    assert_eq!(note.document.as_ref().unwrap().title, "Another remote edit");
    assert!(!note.staged && !note.unstaged);
    let preview = peer.range_preview_while(pending.range, &path, || true).unwrap();
    assert!(preview.formatted.is_some());
    let lines = preview.source.unwrap().lines().unwrap();
    assert!(lines.iter().any(|l| l.content.contains("Remote edit")));
    assert!(lines.iter().any(|l| l.content.contains("Another remote edit")));
    assert!(status.changes.is_empty());
    assert_eq!(peer.head_oid(), original);
    assert_eq!(b.load(&id).unwrap().title.text, "Original");
    assert!(b.git_pull(&auth).unwrap());
    assert_eq!(counts(&peer), (0, 0));

    b.rename(&id, "Local edit").unwrap(); peer.commit("local").unwrap();
    let recent = second.git().status().unwrap().remote_diff.unwrap().range;
    assert!(recent.pulled);
    assert_eq!(recent.commits, 2);
    let preview = peer.range_preview_while(recent, &path, || true).unwrap();
    let lines = preview.source.unwrap().lines().unwrap();
    assert!(lines.iter().any(|l| l.content.contains("Another remote edit")));
    assert!(!lines.iter().any(|l| l.content.contains("Local edit")));
    a.rename(&id, "Remote edit after pull").unwrap(); repo.commit("remote").unwrap(); repo.push(&auth).unwrap();
    peer.fetch_status(&auth).unwrap();
    assert_eq!(counts(&peer), (1, 1));
    let incoming = peer.status().unwrap().remote_diff.unwrap();
    assert!(!incoming.range.pulled);
    let preview = peer.range_preview_while(incoming.range, MANIFEST, || true).unwrap();
    assert!(preview.lines.iter().any(|l| l.content.contains("Remote edit after pull")));
    assert!(!preview.lines.iter().any(|l| l.content.contains("Local edit")));
}

#[test]
fn incoming_changes_use_commit_snapshots_even_with_local_edits() {
    let server = Library::new(); Repository::init_bare(&server.0).unwrap();
    let source = Library::new(); let mut a = source.store(); a.enable_git().unwrap();
    let repo = source.git(); configure(&repo, &server.0);
    let old = a.create_from(&doc("Old note")).unwrap();
    repo.commit("initial").unwrap();
    let auth = Auth::default(); repo.push(&auth).unwrap();
    let target = Library::new(); let mut b = target.store(); b.enable_git().unwrap();
    let peer = target.git(); configure(&peer, &server.0);
    peer.fetch_status(&auth).unwrap();
    assert!(!peer.status().unwrap().has_local_edits());
    assert!(b.git_pull(&auth).unwrap());
    let initial = peer.status().unwrap().remote_diff.unwrap();
    assert!(initial.range.pulled);
    assert_eq!(initial.range.commits, 1);

    b.rename(&old, "Local draft").unwrap();
    a.delete(&old).unwrap(); a.permanently_delete(&old).unwrap();
    let new = a.create_from(&doc("New note")).unwrap();
    repo.commit("replace").unwrap(); repo.push(&auth).unwrap();
    peer.fetch_status(&auth).unwrap();
    let status = peer.status().unwrap();
    assert!(status.has_local_edits());
    let incoming = status.remote_diff.unwrap();
    for (id, kind, title) in [(&old, 'D', "Old note"), (&new, 'A', "New note")] {
        let path = format!("Notes/{id}.xml");
        let change = incoming.changes.iter().find(|c| c.path == path).unwrap();
        assert_eq!(change.kind, kind);
        assert_eq!(change.document.as_ref().unwrap().title, title);
        assert!(peer.range_preview_while(incoming.range, &path, || false).is_err());
        let preview = peer.range_preview_while(incoming.range, &path, || true).unwrap();
        assert!(preview.source.is_some());
    }
    assert!(b.git_pull(&auth).is_err());
    assert_eq!(b.load(&old).unwrap().title.text, "Local draft");
    assert!(!target.0.join(format!("Notes/{new}.xml")).exists());
}

#[test]
fn a_late_status_fetch_leaves_a_newer_tracking_ref_in_place() {
    let server = Library::new(); Repository::init_bare(&server.0).unwrap();
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &server.0);
    let id = store.create_from(&doc("Original")).unwrap();
    repo.commit("initial").unwrap();
    let original = repo.head_oid();
    store.rename(&id, "Updated").unwrap(); repo.commit("updated").unwrap();
    let updated = repo.head_oid();
    let config = repo.config().unwrap();
    let tracking = repo.tracking_ref(&config.remote, &config.branch).unwrap().unwrap();
    repo.update_tracking_after_fetch(&config, &tracking, None, Some(updated)).unwrap();
    repo.update_tracking_after_fetch(&config, &tracking, None, Some(original)).unwrap();
    repo.update_tracking_after_fetch(&config, &tracking, Some(original), None).unwrap();
    assert_eq!(repo.upstream(&tracking).unwrap(), Some(updated));
    repo.update_tracking_after_fetch(&config, &tracking, Some(updated), None).unwrap();
    assert_eq!(repo.upstream(&tracking).unwrap(), None);
}

#[test]
fn cached_status_detects_same_size_asset_edits_and_rechecks_lfs_placeholders() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let path = "Files/test.bin";
    let file = lib.0.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"original").unwrap();
    repo.commit("initial").unwrap();
    let mut cache = StatusCache::default();
    // Cross a second boundary so the initial fingerprint can be cached on Unix.
    #[cfg(unix)]
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(repo.status_cached(&mut cache).unwrap().changes.is_empty());
    let modified = file.metadata().unwrap().modified().unwrap();
    std::fs::write(&file, b"modified").unwrap();
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(modified).unwrap();
    let status = repo.status_cached(&mut cache).unwrap();
    assert!(status.visible_changes().any(|change| change.path == path && change.unstaged));

    let pointer = Pointer::of(b"original");
    std::fs::write(&file, pointer.text()).unwrap();
    assert!(repo.status_cached(&mut cache).unwrap().changes.is_empty());
    std::fs::remove_dir_all(repo.repo.path().join("lfs/objects")).unwrap();
    assert!(repo.status_cached(&mut cache).is_err());
}

#[test]
fn local_push_clone_pull_and_divergence_keep_documents_and_resources_safe() {
    let server = Library::new(); Repository::init_bare(&server.0).unwrap();
    let first = Library::new(); let mut a = first.store(); a.enable_git().unwrap();
    let id = a.create_from(&doc("Original")).unwrap();
    std::fs::create_dir_all(first.0.join(".otter/remote-images")).unwrap();
    std::fs::create_dir_all(first.0.join("Images")).unwrap();
    std::fs::create_dir_all(first.0.join("Files")).unwrap();
    std::fs::create_dir_all(first.0.join(".otter/thumbs")).unwrap();
    std::fs::write(first.0.join("Images/test.png"), b"original image").unwrap();
    std::fs::write(first.0.join(".otter/remote-images/fetch.part"), b"partial download").unwrap();
    std::fs::write(first.0.join("Files/report.pdf"), b"attachment").unwrap();
    std::fs::write(first.0.join(".otter/thumbs/local.png"), b"thumbnail").unwrap();
    let drawing = Store::save_drawing(&first.0, &id, b"drawing source", 400, 200).unwrap();
    assert!(drawing.source.starts_with("Drawings/"));
    configure(&first.git(), &server.0); first.git().commit("initial").unwrap(); first.git().push(&Auth::default()).unwrap();
    let second = Library::new(); LibraryRepo::clone_into(server.0.to_str().unwrap(), &second.0, &Auth::default()).unwrap();
    assert_eq!(LibraryRepo::settings_at(&second.0).unwrap().remote, server.0.to_str().unwrap());
    let mut b = second.store();
    assert_eq!(b.load(&id).unwrap().title.text, "Original");
    assert_eq!(std::fs::read(second.0.join("Images/test.png")).unwrap(), b"original image");
    assert_eq!(std::fs::read(second.0.join("Files/report.pdf")).unwrap(), b"attachment");
    assert_eq!(std::fs::read(second.0.join(&drawing.source)).unwrap(), b"drawing source");
    assert!(!second.0.join(".otter/remote-images/fetch.part").exists());
    assert!(!second.0.join(".otter/thumbs").exists());
    assert!(second.git().status().unwrap().changes.is_empty());
    let attachment = second.0.join("Files/report.pdf");
    std::fs::File::options().write(true).open(&attachment).unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000)).unwrap();
    let attachment_time = std::fs::metadata(&attachment).unwrap().modified().unwrap();
    // An LFS pointer left by an external checkout still needs materializing.
    std::fs::write(second.0.join(&drawing.source), Pointer::of(b"drawing source").text()).unwrap();
    // Built-in sync still uses the configured remote if a Git client edits the mirror.
    let wrong_remote = server.0.join("missing");
    for lib in [&first, &second] { lib.git().repo.remote_set_url("origin", wrong_remote.to_str().unwrap()).unwrap(); }
    a.rename(&id, "Remote update").unwrap();
    std::fs::write(first.0.join("Images/test.png"), b"changed image").unwrap();
    first.git().commit("remote").unwrap(); first.git().push(&Auth::default()).unwrap();
    assert!(b.git_pull(&Auth::default()).unwrap());
    assert_eq!(b.load(&id).unwrap().title.text, "Remote update");
    assert_eq!(std::fs::read(second.0.join("Images/test.png")).unwrap(), b"changed image");
    assert_eq!(std::fs::metadata(&attachment).unwrap().modified().unwrap(), attachment_time);
    assert_eq!(std::fs::read(second.0.join(&drawing.source)).unwrap(), b"drawing source");
    b.rename(&id, "Local draft").unwrap();
    assert!(!b.git_pull(&Auth::default()).unwrap());
    assert_eq!(b.load(&id).unwrap().title.text, "Local draft");
    configure(&second.git(), &server.0); second.git().commit("local").unwrap();
    a.rename(&id, "Diverged remote").unwrap(); first.git().commit("diverged").unwrap(); first.git().push(&Auth::default()).unwrap();
    assert!(b.git_pull(&Auth::default()).unwrap_err().to_string().contains("分叉"));
    assert_eq!(b.load(&id).unwrap().title.text, "Local draft");
    assert!(second.git().push(&Auth::default()).is_err());
}

#[test]
fn commit_and_push_replays_local_commits_and_preserves_partly_staged_drafts() {
    let server = Library::new(); let bare = Repository::init_bare(&server.0).unwrap();
    let source = Library::new(); let mut a = source.store(); a.enable_git().unwrap();
    let first = a.create_from(&doc("First")).unwrap(); let second = a.create_from(&doc("Second")).unwrap();
    let auth = Auth::default(); let repo = source.git(); configure(&repo, &server.0);
    let mut restored = BTreeSet::new();
    let initial = a.git_commit_and_push("initial", &auth, &mut restored).unwrap();
    assert!(initial.committed && !initial.integrated); initial.sync.unwrap();

    let clone = Library::new(); LibraryRepo::clone_into(server.0.to_str().unwrap(), &clone.0, &auth).unwrap();
    let mut b = clone.store(); let peer = clone.git(); configure(&peer, &server.0);
    b.rename(&first, "Local rename").unwrap();
    let before = b.git_commit("rename locally").unwrap().unwrap();
    let mut edit = doc("Local rename"); edit.blocks.push(crate::model::Block::text("staged text"));
    b.save(&first, &edit).unwrap();
    let first_path = format!("Notes/{first}.xml");
    b.git_stage(&first_path, true).unwrap();
    edit.blocks.push(crate::model::Block::text("later draft text")); b.save(&first, &edit).unwrap();
    let draft_body = std::fs::read(clone.0.join(&first_path)).unwrap();
    let draft_note = b.create_from_in(&doc("Draft child"), Some(&first)).unwrap();
    std::fs::create_dir_all(clone.0.join("Files")).unwrap();
    std::fs::write(clone.0.join("Files/draft.pdf"), b"uncommitted attachment").unwrap();
    std::fs::write(clone.0.join("local.txt"), b"untracked unrelated file").unwrap();

    let mut edit = doc("Remote edit"); edit.blocks.push(crate::model::Block::text("new remote text"));
    a.save(&second, &edit).unwrap();
    let remote_note = a.create_from_in(&doc("Remote child"), Some(&second)).unwrap();
    std::fs::create_dir_all(source.0.join("Files")).unwrap();
    std::fs::write(source.0.join("Files/remote.pdf"), b"remote attachment").unwrap();
    let remote = a.git_commit("remote change").unwrap().unwrap(); repo.push(&auth).unwrap();

    let outcome = b.git_commit_and_push("local body", &auth, &mut restored).unwrap();
    assert!(outcome.committed && outcome.integrated); outcome.sync.unwrap();
    let head = peer.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(bare.refname_to_id("refs/heads/main").unwrap(), head.id());
    assert_eq!(head.message().unwrap(), "local body");
    let parent = head.parent(0).unwrap();
    assert_ne!(parent.id().to_string(), before);
    assert_eq!(parent.message().unwrap(), "rename locally");
    assert_eq!(parent.parent_id(0).unwrap().to_string(), remote);
    let saved = peer.revision(&head.id().to_string(), &first).unwrap();
    assert!(saved.contains("staged text") && !saved.contains("later draft text"));
    assert!(head.tree().unwrap().get_path(Path::new("Files/draft.pdf")).is_err());
    assert!(peer.revision(&head.id().to_string(), &draft_note).is_err());
    assert_eq!(std::fs::read(clone.0.join(first_path)).unwrap(), draft_body);
    assert_eq!(std::fs::read(clone.0.join("Files/draft.pdf")).unwrap(), b"uncommitted attachment");
    assert_eq!(std::fs::read(clone.0.join("Files/remote.pdf")).unwrap(), b"remote attachment");
    assert_eq!(std::fs::read(clone.0.join("local.txt")).unwrap(), b"untracked unrelated file");
    assert!(b.load(&second).unwrap().plain_text().contains("new remote text"));
    assert!(b.load(&remote_note).is_ok() && b.load(&draft_note).is_ok());
    assert_eq!(peer.index_tree().unwrap().id(), head.tree_id());
}

#[test]
fn commit_and_push_keeps_local_commit_when_remote_trashes_a_changed_note() {
    for draft_only in [false, true] {
        let server = Library::new(); let bare = Repository::init_bare(&server.0).unwrap();
        let source = Library::new(); let mut a = source.store(); a.enable_git().unwrap();
        let first = a.create_from(&doc("Conflict note")).unwrap(); let second = a.create_from(&doc("Other note")).unwrap();
        let auth = Auth::default(); let repo = source.git(); configure(&repo, &server.0);
        let initial = a.git_commit("initial").unwrap().unwrap(); repo.push(&auth).unwrap();
        let clone = Library::new(); LibraryRepo::clone_into(server.0.to_str().unwrap(), &clone.0, &auth).unwrap();
        let mut b = clone.store(); let peer = clone.git(); configure(&peer, &server.0);
        if draft_only {
            let mut other = doc("Other note"); other.blocks.push(crate::model::Block::text("selected edit"));
            b.save(&second, &other).unwrap(); b.git_stage(&format!("Notes/{second}.xml"), true).unwrap();
        }
        let mut edit = doc("Conflict note"); edit.blocks.push(crate::model::Block::text("keep local edit"));
        b.save(&first, &edit).unwrap();
        let path = b.file_path(&first).unwrap(); let draft = std::fs::read(&path).unwrap();
        a.delete(&first).unwrap(); let remote = a.git_commit("trash the note").unwrap().unwrap(); repo.push(&auth).unwrap();

        let outcome = b.git_commit_and_push("save before sync", &auth, &mut BTreeSet::new()).unwrap();
        assert!(outcome.committed && !outcome.integrated);
        let error = outcome.sync.unwrap_err().to_string();
        assert!(error.contains("同步冲突") && error.contains("Conflict note"), "{error}");
        let head = peer.repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(head.parent_id(0).unwrap().to_string(), initial);
        assert_eq!(head.message().unwrap(), "save before sync");
        assert_eq!(peer.index_tree().unwrap().id(), head.tree_id());
        assert_eq!(std::fs::read(path).unwrap(), draft);
        assert!(b.list_trash().is_empty());
        assert_eq!(bare.refname_to_id("refs/heads/main").unwrap().to_string(), remote);
    }
}

#[test]
fn commit_and_push_retries_the_saved_commit_and_can_fast_forward() {
    let server = Library::new(); let remote_path = server.0.join("remote.git");
    let source = Library::new(); let mut a = source.store(); a.enable_git().unwrap();
    let id = a.create_from(&doc("Local note")).unwrap();
    let repo = source.git(); configure(&repo, &remote_path);
    let auth = Auth::default(); let mut restored = BTreeSet::new();
    let failure = a.git_commit_and_push("saved before network error", &auth, &mut restored).unwrap();
    assert!(failure.committed && !failure.integrated && failure.sync.is_err());
    let saved = repo.head_oid();
    let bare = Repository::init_bare(&remote_path).unwrap();
    let retry = a.git_commit_and_push("retry", &auth, &mut restored).unwrap();
    assert!(!retry.committed && !retry.integrated); retry.sync.unwrap();
    assert_eq!(bare.refname_to_id("refs/heads/main").unwrap(), saved);

    let clone = Library::new(); LibraryRepo::clone_into(remote_path.to_str().unwrap(), &clone.0, &auth).unwrap();
    let mut b = clone.store(); let peer = clone.git(); configure(&peer, &remote_path);
    b.rename(&id, "Remote note").unwrap();
    b.git_commit("remote rename").unwrap(); peer.push(&auth).unwrap();
    let fast_forward = a.git_commit_and_push("sync", &auth, &mut restored).unwrap();
    assert!(!fast_forward.committed && fast_forward.integrated); fast_forward.sync.unwrap();
    assert_eq!(repo.head_oid(), peer.head_oid());
    assert_eq!(a.load(&id).unwrap().title.text, "Remote note");

    bare.reference("refs/heads/main", saved, true, "remote rewind").unwrap();
    let rewound = a.git_commit_and_push("sync", &auth, &mut restored).unwrap();
    assert!(!rewound.committed && !rewound.integrated);
    assert!(rewound.sync.unwrap_err().to_string().contains("历史被改写"));
    assert_eq!(bare.refname_to_id("refs/heads/main").unwrap(), saved);
    assert_eq!(repo.head_oid(), peer.head_oid());
}

#[test]
fn automatic_pull_uses_saved_settings_and_rechecks_the_worktree_before_applying() {
    let server = Library::new(); Repository::init_bare(&server.0).unwrap();
    let source = Library::new(); let mut a = source.store(); a.enable_git().unwrap();
    let id = a.create_from(&doc("Original")).unwrap();
    let auth = Auth::default();
    let repo = source.git(); configure(&repo, &server.0); repo.commit("initial").unwrap(); repo.push(&auth).unwrap();
    let clone = Library::new(); let cloned = LibraryRepo::clone_into(server.0.to_str().unwrap(), &clone.0, &auth).unwrap();
    let mut b = clone.store();
    a.rename(&id, "Remote update").unwrap(); repo.commit("remote").unwrap(); repo.push(&auth).unwrap();

    let mut config = cloned.config().unwrap();
    assert_eq!(config.auto_pull_minutes, 0);
    assert!(cloned.prepare_auto_pull(&auth).unwrap().is_none());
    config.auto_pull_minutes = 5;
    cloned.configure(&config).unwrap();
    assert_eq!(LibraryRepo::settings_at(&clone.0).unwrap().auto_pull_minutes, 5);
    let pending = cloned.prepare_auto_pull(&auth).unwrap().unwrap();
    assert_eq!(b.load(&id).unwrap().title.text, "Original");
    b.rename(&id, "Local draft").unwrap();
    assert!(!b.git_apply_auto_pull(pending).unwrap());
    let pending = cloned.prepare_auto_pull(&auth).unwrap().unwrap();
    let before = (cloned.head_oid(), cloned.local_trees().unwrap());
    assert!(b.git_apply_auto_pull(pending).unwrap_err().is::<DraftConflict>());
    assert_eq!((cloned.head_oid(), cloned.local_trees().unwrap()), before);
    assert_eq!(cloned.status().unwrap().behind, 1);
    assert_eq!(b.load(&id).unwrap().title.text, "Local draft");

    b.git_discard(MANIFEST).unwrap();
    let pending = cloned.prepare_auto_pull(&auth).unwrap().unwrap();
    config.auto_pull_minutes = 0;
    cloned.configure(&config).unwrap();
    assert!(!b.git_apply_auto_pull(pending).unwrap());
    config.auto_pull_minutes = 5;
    cloned.configure(&config).unwrap();
    let pending = cloned.prepare_auto_pull(&auth).unwrap().unwrap();
    assert!(b.git_apply_auto_pull(pending).unwrap());
    assert_eq!(b.load(&id).unwrap().title.text, "Remote update");
    let status = cloned.status().unwrap();
    assert_eq!((status.ahead, status.behind), (0, 0));
    let recent = status.remote_diff.unwrap();
    assert!(recent.range.pulled);
    assert_eq!(recent.changes[0].path, MANIFEST);
    assert!(cloned.prepare_auto_pull(&auth).unwrap().is_none());
}

#[test]
fn lfs_rejects_corruption_and_no_tokens_enter_repo_config() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); let cache = lfs::Lfs::new(repo.repo.path());
    let p = cache.store(b"contents").unwrap();
    let path = repo.repo.path().join("lfs/objects").join(&p.oid[..2]).join(&p.oid[2..4]).join(&p.oid);
    std::fs::write(path, b"tampered").unwrap();
    assert!(cache.read(&p).is_err());
    assert!(Pointer::parse(b"version https://git-lfs.github.com/spec/v1\noid sha256:../bad\nsize 2\n").is_err());
    assert!(repo.configure(&Config { remote: "https://user:secret@example.invalid/repo.git".into(), ..Default::default() }).is_err());
    assert!(!std::fs::read_to_string(repo.repo.path().join("config")).unwrap().contains("secret"));
    assert!(http_url("http://example.invalid/lfs").is_err());
    assert!(safe_path(&lib.0, "../outside").is_err());
}

#[cfg(unix)]
#[test]
fn git_refuses_symlinks_and_parent_repositories() {
    let parent = Library::new(); Repository::init(&parent.0).unwrap();
    let child = parent.0.join("child"); std::fs::create_dir(&child).unwrap();
    assert!(LibraryRepo::check_location(&child).is_err());
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    std::fs::create_dir_all(lib.0.join("Images")).unwrap();
    std::os::unix::fs::symlink("/etc/hosts", lib.0.join("Images/leak.png")).unwrap();
    assert!(lib.git().status().is_err());
}

#[test]
fn restoring_an_attachment_preserves_in_place_edits_and_reuses_the_restored_file() {
    use std::fs;
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let (id, _) = store.create().unwrap();
    let input = Library::new(); let path = input.0.join("info.txt");
    fs::write(&path, b"original").unwrap();
    let src = crate::store::copy_attachment(&lib.0, &id, &path).unwrap();
    let note = crate::docxml::parse(&format!(r#"<title>Doc</title><source path="{src}" name="info.txt"/>"#)).unwrap();
    store.save(&id, &note).unwrap();
    let old = repo.commit("base").unwrap().unwrap();
    fs::write(lib.0.join(&src), b"edited").unwrap();
    repo.commit("edit attachment").unwrap();
    let version = format!("git:0-{old}");
    let restored = store.restore_version(&id, &version).unwrap().asset_sources();
    assert!(restored[0].starts_with(&format!("Files/{id}/")) && restored[0].ends_with("/info.txt"));
    assert_eq!(store.restore_version(&id, &version).unwrap().asset_sources(), restored);
    assert_eq!(fs::read(lib.0.join(&restored[0])).unwrap(), b"original");
    assert_eq!(fs::read(lib.0.join(src)).unwrap(), b"edited");
}

#[test]
fn discarding_manifest_moves_snapshots_and_labels_in_both_directions() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let id = store.create_from(&doc("Active")).unwrap();
    repo.commit("base").unwrap();
    store.save_version_now(&id).unwrap();
    let name = store.versions(&id)[0].name.clone();
    store.set_version_label(&id, &name, Some("saved")).unwrap();
    let check = |s: &Store| {
        assert_eq!(s.versions(&id)[0].label.as_deref(), Some("saved"));
        assert_eq!(s.version_document(&id, &name).unwrap().title.text, "Active");
    };
    store.delete(&id).unwrap();
    store.git_discard("metadata.json").unwrap();
    assert!(store.load(&id).is_ok());
    check(&store);
    store.delete(&id).unwrap();
    repo.commit("trash").unwrap();
    store.restore(&id).unwrap();
    store.git_discard("metadata.json").unwrap();
    assert_eq!(store.list_trash().len(), 1);
    check(&store);
}

#[test]
fn reopening_after_an_external_manifest_checkout_recovers_snapshots_and_labels() {
    let lib = Library::new(); let mut s = lib.store(); s.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let id = s.create_from(&doc("Offline")).unwrap();
    repo.commit("active").unwrap();
    s.save_version_now(&id).unwrap();
    let name = s.versions(&id)[0].name.clone();
    s.set_version_label(&id, &name, Some("keep")).unwrap();
    for trashed in [false, true] {
        if trashed {
            s.delete(&id).unwrap();
            repo.commit("deleted").unwrap();
            s.restore(&id).unwrap();
        } else { s.delete(&id).unwrap(); }
        drop(s);
        repo.discard("metadata.json").unwrap();
        s = lib.store();
        assert_eq!(!s.list_trash().is_empty(), trashed);
        assert_eq!(s.versions(&id).len(), 1);
        assert_eq!(s.versions(&id)[0].label.as_deref(), Some("keep"));
        assert_eq!(s.version_document(&id, &name).unwrap().title.text, "Offline");
    }
}

#[test]
fn historical_images_and_titles_are_independent_of_current_files() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let mut document = doc("Old title");
    document.blocks = vec![crate::model::Block::new(crate::model::BlockKind::Image { src_kind: "path".into(), src: "Images/image.png".into(),
        width: None, height: None, caption: None, crop: None }, RichText::default())];
    std::fs::create_dir_all(lib.0.join("Images")).unwrap();
    std::fs::write(lib.0.join("Images/image.png"), b"old picture").unwrap();
    let id = store.create_from(&document).unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let commit = repo.commit("old").unwrap().unwrap();
    store.load_for_edit(&id, false).unwrap();
    store.rename(&id, "Current title").unwrap();
    std::fs::write(lib.0.join("Images/image.png"), b"current picture").unwrap();
    document.title = RichText::plain("Current title");
    store.save(&id, &document).unwrap();
    repo.commit("current").unwrap();
    assert_eq!(store.git_versions(&id).unwrap().len(), 2);
    let range = repo.remote_diff("main", Some(Oid::from_str(&commit).unwrap()), Some(repo.head_oid()), 0, 1).unwrap().unwrap().range;
    let diff = repo.range_preview_while(range, &format!("Notes/{id}.xml"), || true).unwrap().formatted.unwrap();
    for (doc, expected) in [(diff.old, "old picture"), (diff.new, "current picture")] {
        let src = &doc.asset_sources()[0];
        assert!(src.starts_with(".otter/git-preview/"));
        assert_eq!(std::fs::read(lib.0.join(src)).unwrap(), expected.as_bytes());
    }
    let version = store.git_versions(&id).unwrap().into_iter().find(|v| v.name.ends_with(&commit)).unwrap();
    let preview = store.version_document(&id, &version.name).unwrap();
    assert_eq!(preview.title.text, "Old title");
    let source = &preview.asset_sources()[0];
    assert!(source.starts_with(".otter/git-preview/"));
    assert_eq!(std::fs::read(lib.0.join(source)).unwrap(), b"old picture");
    assert_eq!(std::fs::read(lib.0.join("Images/image.png")).unwrap(), b"current picture");
    let restored = store.restore_version(&id, &version.name).unwrap();
    assert_eq!(restored.title.text, "Old title");
    assert!(restored.asset_sources()[0].starts_with(&format!("Images/{id}/")));
    assert_eq!(std::fs::read(lib.0.join(&restored.asset_sources()[0])).unwrap(), b"old picture");
    assert_eq!(std::fs::read(lib.0.join("Images/image.png")).unwrap(), b"current picture");
    let copy = store.version_copy_document(&id, &version.name).unwrap();
    let copy = store.create_from(&copy).unwrap();
    let source = &store.load(&copy).unwrap().asset_sources()[0];
    assert!(Path::new(source).starts_with(Path::new("Images").join(copy)));
    assert_eq!(std::fs::read(lib.0.join(source)).unwrap(), b"old picture");
}

#[test]
fn drawing_history_reads_assets_without_materializing_previews() {
    use crate::model::{Block, BlockKind};
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("Drawing history")).unwrap();
    let mut drawing = Store::save_drawing(&lib.0, &id, b"first drawing", 400, 200).unwrap();
    assert!(drawing.preview.is_empty());
    assert_eq!(std::fs::read_dir(lib.0.join("Drawings")).unwrap().count(), 1);
    // Older notes can carry an existing PNG. A read-only history view uses
    // the committed copy in memory even if the working file has changed.
    std::fs::create_dir_all(lib.0.join("Images")).unwrap();
    drawing.preview = "Images/old.png".into();
    std::fs::write(lib.0.join(&drawing.preview), b"first preview").unwrap();
    let mut document = doc("Drawing history");
    document.blocks = vec![Block::new(BlockKind::Drawing(drawing.clone()), RichText::default())];
    store.save(&id, &document).unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let old = repo.commit("legacy drawing").unwrap().unwrap();

    let previous = Pointer::of(b"first drawing");
    let next = Store::update_drawing(&lib.0, &id, &drawing.source, &previous, b"second drawing", 200, 400).unwrap();
    assert_eq!(next.source, drawing.source);
    assert!(Store::update_drawing(&lib.0, &id, &drawing.source, &previous, b"stale drawing", 200, 400).is_err());
    document.blocks[0].kind = BlockKind::Drawing(next.clone());
    store.save(&id, &document).unwrap();
    let head = repo.commit("drawing with source only").unwrap().unwrap();
    let xml = repo.revision(&head, &id).unwrap();
    assert!(!xml.contains("preview="));
    assert_eq!(crate::docxml::serialize(&crate::docxml::parse(&xml).unwrap()), xml);
    std::fs::write(lib.0.join(&drawing.preview), b"working preview").unwrap();

    let historical = store.version_document(&id, &format!("git:0-{old}")).unwrap();
    let BlockKind::Drawing(old_draw) = &historical.blocks[0].kind else { panic!("expected a drawing") };
    assert_eq!(crate::store::read_drawing_asset(&lib.0, &old_draw.source, 1024).unwrap(), b"first drawing");
    assert_eq!(crate::store::read_drawing_asset(&lib.0, &old_draw.preview, 1024).unwrap(), b"first preview");
    assert!(crate::store::read_drawing_asset(&lib.0, &old_draw.preview, 3).is_err());
    let historical = store.version_document(&id, &format!("git:0-{head}")).unwrap();
    let BlockKind::Drawing(new_draw) = &historical.blocks[0].kind else { panic!("expected a drawing") };
    assert!(new_draw.preview.is_empty());
    assert_eq!(crate::store::read_drawing_asset(&lib.0, &new_draw.source, 1024).unwrap(), b"second drawing");
    assert!(!lib.0.join(".otter/git-preview").exists());
    let final_source = b"third drawing";
    let latest = Store::update_drawing(&lib.0, &id, &drawing.source, &Pointer::of(b"second drawing"), final_source, 200, 400).unwrap();
    assert_eq!(latest, next);
    let latest_commit = repo.commit("drawing source changed without editing the note").unwrap().unwrap();
    assert_eq!(repo.revision(&latest_commit, &id).unwrap(), xml);
    assert_eq!(repo.history(Some(&id), 80).unwrap().into_iter().map(|c| c.id).collect::<Vec<_>>(), vec![latest_commit.clone(), head, old.clone()]);
    let historical = store.version_document(&id, &format!("git:0-{latest_commit}")).unwrap();
    let BlockKind::Drawing(latest_draw) = &historical.blocks[0].kind else { panic!("expected a drawing") };
    assert_eq!(crate::store::read_drawing_asset(&lib.0, &latest_draw.source, 1024).unwrap(), final_source);
    assert_eq!(std::fs::read_dir(lib.0.join("Drawings")).unwrap().count(), 1);
    assert_eq!(std::fs::read_dir(lib.0.join("Images").join(&id)).unwrap().count(), 1);
    let copy = store.version_copy_document(&id, &format!("git:0-{old}")).unwrap();
    let BlockKind::Drawing(copy_draw) = &copy.blocks[0].kind else { panic!("expected a drawing") };
    assert_ne!(copy_draw.source, drawing.source);
    assert_eq!(crate::store::read_drawing_asset(&lib.0, &copy_draw.source, 1024).unwrap(), b"first drawing");
    assert_eq!(crate::store::read_drawing_asset(&lib.0, &drawing.source, 1024).unwrap(), final_source);
}

#[test]
fn historical_images_with_windows_paths_use_committed_assets() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    std::fs::create_dir_all(lib.0.join("Images/nested")).unwrap();
    std::fs::write(lib.0.join("Images/nested/image.png"), b"old picture").unwrap();
    let mut ids = Vec::new();
    for source in [r"Images\nested\image.png", r"C:\Notes\Images\nested\image.png"] {
        let mut document = doc("Windows image");
        document.blocks = vec![crate::model::Block::new(crate::model::BlockKind::Image { src_kind: "path".into(), src: source.into(),
            width: None, height: None, caption: None, crop: None }, RichText::default())];
        ids.push(store.create_from(&document).unwrap());
    }
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let commit = repo.commit("old").unwrap().unwrap();
    std::fs::write(lib.0.join("Images/nested/image.png"), b"current picture").unwrap();
    for id in ids {
        let version = store.git_versions(&id).unwrap().into_iter().find(|v| v.name.ends_with(&commit)).unwrap();
        let preview = store.version_document(&id, &version.name).unwrap();
        let source = &preview.asset_sources()[0];
        assert!(source.starts_with(".otter/git-preview/"), "{source}");
        assert_eq!(std::fs::read(lib.0.join(source)).unwrap(), b"old picture");
        let restored = store.restore_version(&id, &version.name).unwrap();
        let source = &restored.asset_sources()[0];
        assert!(source.starts_with("Images/"), "{source}");
        assert_eq!(std::fs::read(lib.0.join(source)).unwrap(), b"old picture");
    }
    assert_eq!(std::fs::read(lib.0.join("Images/nested/image.png")).unwrap(), b"current picture");
}

#[test]
fn failed_fast_forward_restores_files_head_and_index() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("saved")).unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0); repo.commit("saved").unwrap();
    let old_head = repo.repo.head().unwrap().target().unwrap();
    let old_index = std::fs::read(repo.repo.path().join("index")).unwrap();
    let old_body = std::fs::read(store.file_path(&id).unwrap()).unwrap();
    let path = store.file_path(&id).unwrap().strip_prefix(&lib.0).unwrap().to_str().unwrap().to_string();
    let changed = repo.repo.blob(b"<title>replacement</title><p>changed</p>").unwrap();
    // A locked ref makes the final atomic HEAD update fail after files were written.
    let lock = repo.repo.path().join("refs/heads/main.lock"); std::fs::write(&lock, "locked").unwrap();
    let tree = repo.repo.head().unwrap().peel_to_tree().unwrap();
    assert!(repo.apply_updates(&BTreeMap::from([(path.as_str(), Some(changed))]), &tree, old_head, "main", old_head, "test").is_err());
    assert_eq!(std::fs::read(store.file_path(&id).unwrap()).unwrap(), old_body);
    assert_eq!(repo.repo.head().unwrap().target().unwrap(), old_head);
    assert_eq!(std::fs::read(repo.repo.path().join("index")).unwrap(), old_index);
}

#[test]
fn embedded_operations_run_with_an_empty_path() {
    if std::env::var_os("OTTER_GIT_TEST_NO_COMMANDS").is_some() {
        local_push_clone_pull_and_divergence_keep_documents_and_resources_safe();
        return;
    }
    let bin = Library::new();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "git::tests::embedded_operations_run_with_an_empty_path", "--nocapture"])
        .env("PATH", &bin.0).env("OTTER_GIT_TEST_NO_COMMANDS", "1").output().unwrap();
    assert!(result.status.success(), "{}\n{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
}

#[test]
fn virtual_library_adopts_notes_but_keeps_hierarchy_in_manifest() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("Display title")).unwrap();
    let old = store.file_path(&id).unwrap();
    std::fs::create_dir(lib.0.join("external")).unwrap();
    std::fs::rename(&old, lib.0.join("external").join(old.file_name().unwrap())).unwrap();
    std::fs::write(lib.0.join("Notes/imported.xml"), "<title>imported</title><p>Text</p>").unwrap();
    let entries = store.list();
    let existing = entries.iter().find(|e| e.id == id).unwrap();
    assert_eq!(existing.title, "Display title");
    let imported = entries.iter().find(|e| e.title == "imported").unwrap();
    assert_eq!(store.file_path(&imported.id).unwrap().file_stem().unwrap().to_str().unwrap(), imported.id);
    assert!(!lib.0.join("Notes/imported.xml").exists());
    assert!(entries.iter().all(|e| e.meta.parent.is_none()));
    assert!(store.load(&id).is_err());
    std::fs::rename(lib.0.join("external").join(old.file_name().unwrap()), old).unwrap();
    assert!(lib.git().status().is_ok());
}

#[test]
fn clone_uses_the_remote_default_branch() {
    let server = Library::new(); let bare = Repository::init_bare(&server.0).unwrap(); bare.set_head("refs/heads/trunk").unwrap();
    let source = Library::new(); let mut store = source.store(); store.enable_git().unwrap();
    let repo = source.git(); repo.repo.set_head("refs/heads/trunk").unwrap();
    configure(&repo, &server.0);
    let id = store.create_from(&doc("Trunk note")).unwrap();
    repo.commit("on trunk").unwrap(); repo.push(&Auth::default()).unwrap();
    let destination = Library::new();
    let repo = LibraryRepo::clone_into(server.0.to_str().unwrap(), &destination.0, &Auth::default()).unwrap();
    assert_eq!(repo.config().unwrap().branch, "trunk");
    assert_eq!(destination.store().load(&id).unwrap().title.text, "Trunk note");
}

#[test]
fn virtual_empty_folders_survive_clone_and_are_not_treated_as_pristine() {
    let server = Library::new(); Repository::init_bare(&server.0).unwrap();
    let first = Library::new(); let mut a = first.store();
    let folder = a.create_from_in(&doc("Empty"), None).unwrap(); a.enable_git().unwrap();
    configure(&first.git(), &server.0); first.git().commit("empty virtual folder").unwrap(); first.git().push(&Auth::default()).unwrap();
    let second = Library::new(); LibraryRepo::clone_into(server.0.to_str().unwrap(), &second.0, &Auth::default()).unwrap();
    let entries = second.store().list(); assert_eq!(entries.len(), 1); assert_eq!(entries[0].id, folder); assert_eq!(entries[0].title, "Empty");
    assert!(!second.0.join("Empty").exists());
    let local = Library::new(); let mut draft = local.store(); let own = draft.create_from_in(&doc("Unsaved folder"), None).unwrap();
    draft.enable_git().unwrap(); configure(&local.git(), &server.0);
    assert!(draft.git_pull(&Auth::default()).is_err()); assert!(draft.list().iter().any(|e| e.id == own));
}

#[test]
fn change_previews_compare_managed_text_and_keep_binary_assets_out() {
    use crate::diff::Kind::{Added, Removed, Same};
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let mut first = doc("Preview note");
    first.blocks = vec![crate::model::Block::text("Before")];
    let id = store.create_from(&first).unwrap();
    let path = format!("Notes/{id}.xml");
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let added = repo.change_preview(&path).unwrap();
    assert_eq!(added.title, "Preview note");
    assert_eq!(added.source.unwrap().lines().unwrap().into_iter().filter(|row| row.kind == Added).count(), 2);
    assert_eq!(added.formatted.unwrap().into_rows().filter(|row| row.kind == Added).count(), 2);
    assert!(repo.change_preview("../outside").is_err());
    std::fs::write(lib.0.join("unmanaged.txt"), "private").unwrap();
    assert!(repo.change_preview("unmanaged.txt").is_err());
    repo.commit("before").unwrap();
    let original = std::fs::read_to_string(lib.0.join(&path)).unwrap();
    std::fs::write(lib.0.join(&path), format!("\n{original}")).unwrap();
    let formatting = repo.change_preview(&path).unwrap();
    assert!(formatting.source.unwrap().lines().unwrap().is_empty());
    assert!(formatting.formatted.unwrap().into_rows().next().is_none());
    std::fs::write(lib.0.join(&path), original.replace("Before", "<b>Before</b>")).unwrap();
    let styled = repo.change_preview(&path).unwrap();
    assert!(styled.formatted.unwrap().into_rows().any(|row| row.kind == Added && row.content.text.runs[0].marks.bold));
    let body = format!(" \t\n{}", original.replace("Before", "After"));
    std::fs::write(lib.0.join(&path), body).unwrap();
    let changed = repo.change_preview(&path).unwrap();
    let source = changed.source.unwrap().lines().unwrap();
    assert_eq!(source.iter().map(|row| (row.kind, row.number)).collect::<Vec<_>>(), [(Same, 2), (Removed, 2), (Added, 3)]);
    let rows = changed.formatted.unwrap().into_rows().collect::<Vec<_>>();
    assert_eq!(rows.iter().map(|row| (row.kind, row.number)).collect::<Vec<_>>(), [(Same, 1), (Removed, 2), (Added, 2)]);
    assert_eq!(rows[0].content.text.text, "Preview note");
    assert_eq!(rows[2].content.text.text, "After");
    std::fs::write(lib.0.join(&path), "<p>broken").unwrap();
    let invalid = repo.change_preview(&path).unwrap();
    assert!(invalid.formatted.is_none());
    assert!(invalid.lines.iter().any(|row| row.kind == Added && row.content == "<p>broken"));
    std::fs::create_dir_all(lib.0.join("Images")).unwrap();
    std::fs::write(lib.0.join("Images/image.png"), b"image content").unwrap();
    let binary = repo.change_preview("Images/image.png").unwrap();
    assert!(binary.binary && binary.lines.is_empty());
    store.create_from(&doc("Markdown")).unwrap();
    let metadata = repo.change_preview(MANIFEST).unwrap();
    assert!(!metadata.binary && metadata.source.is_none());
    // A permanently removed note is still readable from HEAD and its old metadata.
    let mut metadata: serde_json::Value = serde_json::from_slice(&std::fs::read(lib.0.join(MANIFEST)).unwrap()).unwrap();
    metadata["notes"] = serde_json::json!([]);
    std::fs::write(lib.0.join(MANIFEST), serde_json::to_vec(&metadata).unwrap()).unwrap();
    std::fs::remove_file(lib.0.join(&path)).unwrap();
    let removed = repo.change_preview(&path).unwrap();
    assert_eq!(removed.title, "Preview note");
    assert_eq!(removed.formatted.unwrap().into_rows().filter(|row| row.kind == Removed).count(), 2);
}

#[test]
fn change_previews_isolate_the_selection_and_keep_the_source_snapshot() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("Selected")).unwrap();
    let path = format!("Notes/{id}.xml");
    let repo = lib.git();
    // A malformed unrelated pointer would fail a full worktree scan.
    std::fs::create_dir_all(lib.0.join("Files")).unwrap();
    std::fs::write(lib.0.join("Files/other"), b"version https://git-lfs.github.com/spec/v1\nbroken").unwrap();
    assert!(repo.read_worktree(false, None).is_err());
    let preview = repo.change_preview(&path).unwrap();
    std::fs::write(lib.0.join(&path), "<p>later</p>").unwrap();
    let lines = preview.source.unwrap().lines().unwrap();
    assert!(lines.iter().any(|row| row.content.contains("Selected")));
    assert!(!lines.iter().any(|row| row.content.contains("later")));
    for unmanaged in ["Notes/unlisted.xml", "Files/.hidden", "Files/.atomic-write.tmp"] {
        std::fs::write(lib.0.join(unmanaged), "ignored").unwrap();
        assert!(repo.change_preview(unmanaged).is_err());
    }
}

#[test]
fn change_previews_stop_when_selection_expires() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let mut document = doc("Cancel");
    document.blocks = (0..100).map(|_| crate::model::Block::text("paragraph")).collect();
    let path = format!("Notes/{}.xml", store.create_from(&document).unwrap());
    let checks = std::cell::Cell::new(0);
    let result = lib.git().change_preview_while(&path, || {
        checks.set(checks.get() + 1);
        checks.get() < 10
    });
    assert_eq!(result.err().unwrap().to_string(), "已取消预览");
    assert_eq!(checks.get(), 10);
}

#[test]
fn change_previews_follow_drawing_versions_through_permanent_deletion() {
    use crate::{diff::Kind, model::{Block, BlockKind}, store::read_drawing_asset};
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let mut document = doc("Design");
    let id = store.create_from(&document).unwrap();
    let path = format!("Notes/{id}.xml");
    let drawing = Store::save_drawing(&lib.0, &id, b"original", 400, 200).unwrap();
    let board = drawing.source.clone();
    let mut quote = Block::new(BlockKind::Quote, RichText::default());
    quote.children.push(Block::new(BlockKind::Drawing(drawing), RichText::default()));
    document.blocks = vec![quote];
    store.save(&id, &document).unwrap();
    let read = |src: &str| read_drawing_asset(&lib.0, src, 1024).unwrap();
    let drawings = || repo.change_preview(&path).unwrap().formatted.unwrap().into_rows().filter_map(|row| {
        let BlockKind::Drawing(d) = &row.content.children.first()?.kind else { return None };
        Some((row.kind, read(&d.source)))
    }).collect::<Vec<_>>();
    let added = repo.change_preview(&board).unwrap();
    assert!(!added.from_index);
    assert_eq!(added.title, "Design");
    assert_eq!(added.drawing.unwrap(), [None, Some(board.clone())]);
    repo.commit("initial").unwrap();
    assert!(drawings().is_empty());

    // Identical XML, including dimensions. Only the scene changed.
    Store::update_drawing(&lib.0, &id, &board, &Pointer::of(b"original"), b"edited", 400, 200).unwrap();
    let status = repo.status().unwrap();
    assert_eq!(status.visible_changes().map(|c| c.path.as_str()).collect::<Vec<_>>(), [board.as_str()]);
    let [old, new] = repo.change_preview(&board).unwrap().drawing.unwrap();
    assert_eq!(read(&old.unwrap()), b"original");
    assert_eq!(read(&new.unwrap()), b"edited");
    assert_eq!(drawings(), [(Kind::Removed, b"original".to_vec()), (Kind::Added, b"edited".to_vec())]);
    assert!(repo.change_preview(&path).unwrap().source.unwrap().lines().unwrap().is_empty());
    // A staged LFS placeholder also resolves to pixels through its cached object.
    repo.stage(&board).unwrap();
    std::fs::write(lib.0.join(&board), Pointer::of(b"edited").text()).unwrap();
    let [old, new] = repo.change_preview(&board).unwrap().drawing.unwrap();
    assert_eq!(read(&old.unwrap()), b"original");
    assert_eq!(read(&new.unwrap()), b"edited");
    assert_eq!(drawings(), [(Kind::Removed, b"original".to_vec()), (Kind::Added, b"edited".to_vec())]);
    std::fs::write(lib.0.join(&board), b"edited").unwrap();
    store.rename(&id, "Review").unwrap();
    assert_eq!(repo.status().unwrap().changes.iter().find(|c| c.path == board).unwrap().document.as_ref().map(|d| d.title.as_str()), Some("Review"));

    store.delete(&id).unwrap();
    repo.commit("in trash").unwrap();
    store.permanently_delete(&id).unwrap();
    repo.stage_all().unwrap();
    let status = repo.status().unwrap();
    for file in [&path, &board] {
        let change = status.visible_changes().find(|c| &c.path == file).unwrap();
        assert_eq!((change.kind, change.document.as_ref().map(|d| d.title.as_str())), ('D', Some("Review")));
        assert_eq!(repo.change_preview(file).unwrap().title, "Review");
    }
    let [old, new] = repo.change_preview(&board).unwrap().drawing.unwrap();
    assert!(new.is_none());
    assert_eq!(read(&old.unwrap()), b"edited");
    assert_eq!(drawings(), [(Kind::Removed, b"edited".to_vec())]);
    assert!(!lib.0.join(&board).exists() && !lib.0.join(".otter/git-preview").exists());
}

#[test]
fn staged_then_purged_note_uses_index_for_breadcrumb_body_and_drawing() {
    use crate::{diff::Kind, model::{Block, BlockKind}, store::read_drawing_asset};
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let parent = store.create_from(&doc("Original folder")).unwrap();
    repo.commit("before adding the note").unwrap();
    let mut note = doc("Sketch");
    let id = store.create_from_in(&note, Some(&parent)).unwrap();
    let drawing = Store::save_drawing(&lib.0, &id, b"staged scene", 400, 200).unwrap();
    let board = drawing.source.clone();
    note.blocks = vec![Block::new(BlockKind::Drawing(drawing), RichText::default())];
    store.save(&id, &note).unwrap();
    repo.stage_all().unwrap();
    store.rename(&parent, "Moved folder").unwrap();
    store.delete(&id).unwrap();
    store.permanently_delete(&id).unwrap();

    let path = format!("Notes/{id}.xml");
    let status = repo.status().unwrap();
    for file in [&path, &board] {
        let change = status.visible_changes().find(|c| &c.path == file).unwrap();
        assert!(change.staged && change.unstaged);
        let doc = change.document.as_ref().unwrap();
        assert_eq!(doc.id, id);
        assert_eq!(doc.parents, ["Original folder"]);
        let preview = repo.change_preview(file).unwrap();
        assert!(preview.from_index);
        assert_eq!(preview.title, "Sketch");
    }
    let [old, new] = repo.change_preview(&board).unwrap().drawing.unwrap();
    assert!(new.is_none());
    let old = old.unwrap();
    assert_eq!(read_drawing_asset(&lib.0, &old, 1024).unwrap(), b"staged scene");
    let body = repo.change_preview(&path).unwrap();
    let row = body.formatted.unwrap().into_rows().find(|r| matches!(r.content.kind, BlockKind::Drawing(_))).unwrap();
    assert_eq!(row.kind, Kind::Removed);
    let BlockKind::Drawing(d) = row.content.kind else { unreachable!() };
    assert_eq!(d.source, old);
    assert!(!lib.0.join(&board).exists());
}

#[test]
fn change_previews_report_edits_after_1200_lines_and_blocks() {
    use crate::diff::Kind::{Added, Removed, Same};
    use std::fmt::Write as _;
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let xml_id = store.create_from(&doc("Long XML")).unwrap();
    let xml = format!("Notes/{xml_id}.xml");
    let mut old_xml = String::from("<title>Long XML</title>\n");
    for i in 1..=5000 {
        writeln!(old_xml, "<p>Line {i}</p>").unwrap();
    }
    std::fs::write(lib.0.join(&xml), &old_xml).unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    repo.commit("long files").unwrap();
    let new_xml = old_xml.replace("<p>Line 2500</p>", "<p>Inserted</p>\n<p>Line 2500</p>")
        .replace("<p>Line 5000</p>", "<p><b>Line 5000</b></p>");
    std::fs::write(lib.0.join(&xml), new_xml).unwrap();

    let positions = |rows: &[crate::diff::DiffChange<String>]| rows.iter().map(|row| (row.kind, row.number)).collect::<Vec<_>>();
    let expected = [
        (Same, 2497), (Same, 2498), (Same, 2499), (Added, 2500), (Same, 2501), (Same, 2502), (Same, 2503),
        (Same, 4998), (Same, 4999), (Same, 5000), (Removed, 5000), (Added, 5001),
    ];
    let xml = repo.change_preview(&xml).unwrap();
    let source = xml.source.unwrap().lines().unwrap();
    let expected = expected.map(|(kind, number)| (kind, number + 1));
    assert_eq!(positions(&source), expected);
    assert_eq!(source.last().unwrap().content, "<p><b>Line 5000</b></p>");
    let formatted = xml.formatted.unwrap().into_rows().collect::<Vec<_>>();
    assert_eq!(formatted.iter().map(|row| (row.kind, row.number)).collect::<Vec<_>>(), expected);
    let last = &formatted.last().unwrap().content;
    assert_eq!(last.text.text, "Line 5000");
    assert!(last.text.runs[0].marks.bold);
}

#[test]
fn legacy_git_settings_are_imported_once_and_saved_with_the_mirror() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git();
    let remote = "ssh://git@git.example.invalid:2222/notes.git";
    let endpoint = "https://lfs.example.invalid:8443/notes.git/info/lfs";
    let ca = "http.https://lfs.example.invalid:8443.sslCAInfo";
    let ca_slash = "http.https://lfs.example.invalid:8443/.sslCAInfo";
    repo.repo.remote("origin", remote).unwrap();
    let mut local = repo.repo.config().unwrap().open_level(git2::ConfigLevel::Local).unwrap();
    for (key, value) in [("user.name", "Original"), ("user.email", "notes@example.invalid"), ("otter.sshKey", "~/.ssh/notes"),
        ("lfs.url", endpoint), (ca, "/tmp/notes-ca.crt"), ("filter.lfs.process", "git-lfs filter-process")] {
        local.set_str(key, value).unwrap();
    }
    let settings = lib.0.join(".otter/git.json");
    assert!(!settings.exists());
    let store = Store::open_library_at(lib.0.clone()).unwrap();
    assert!(store.warnings.is_empty());
    let original = std::fs::read(&settings).unwrap();
    let mut saved = LibraryRepo::settings_at(&lib.0).unwrap();
    assert_eq!((saved.name.as_str(), saved.remote.as_str(), saved.lfs_url.as_str()), ("Original", remote, endpoint));
    assert_eq!((saved.ssh_key.as_str(), saved.lfs_ca_info.as_str()), ("~/.ssh/notes", "/tmp/notes-ca.crt"));
    local.set_str("user.name", "External").unwrap();
    local.set_str("lfs.url", "https://other.example.invalid/notes.git").unwrap();
    repo.repo.remote_set_url("origin", "https://other.example.invalid/notes.git").unwrap();
    let mut store = Store::open_library_at(lib.0.clone()).unwrap();
    assert_eq!(std::fs::read(&settings).unwrap(), original);
    assert_eq!(repo.status().unwrap().remote, remote);
    store.create_from(&doc("A note")).unwrap();
    store.git_commit("From Otter").unwrap().unwrap();
    assert_eq!(repo.repo.head().unwrap().peel_to_commit().unwrap().author().name().unwrap(), "Original");

    saved.name = " Updated ".into();
    let lock = repo.repo.path().join("config.lock");
    std::fs::write(&lock, "").unwrap();
    assert!(repo.configure(&saved).is_err());
    assert_eq!(std::fs::read(&settings).unwrap(), original);
    std::fs::remove_file(lock).unwrap();
    repo.configure(&saved).unwrap();
    assert_eq!(LibraryRepo::settings_at(&lib.0).unwrap().name, "Updated");
    for (key, expected) in [("user.name", "Updated"), ("remote.origin.url", remote), ("lfs.url", endpoint),
        (ca, "/tmp/notes-ca.crt"), (ca_slash, "/tmp/notes-ca.crt"), ("filter.lfs.process", "git-lfs filter-process")] {
        assert_eq!(local.get_string(key).unwrap(), expected);
    }
}

#[test]
fn ssh_and_ca_configuration_round_trip_without_saving_secrets() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git();
    let path = repo.repo.path().join("config");
    let mut config = Config { remote: "ssh://git@git.example.invalid:2222/iuxt/notebook.git".into(),
        name: "Test".into(), email: "test@example.invalid".into(), ssh_key: "~/.ssh/notes_key".into(), lfs_ca_info: "/tmp/otter-test-ca.crt".into(), ..Default::default() };
    repo.configure(&config).unwrap();
    let bare = "http.https://git.example.invalid.sslCAInfo";
    let slash = "http.https://git.example.invalid/.sslCAInfo";
    let bare_section = "[http \"https://git.example.invalid\"]\n\tsslCAInfo = /tmp/otter-test-ca.crt\n";
    let slash_section = "[http \"https://git.example.invalid/\"]\n\tsslCAInfo = /tmp/otter-test-ca.crt\n";
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(bare_section) && text.contains(slash_section));

    // An unchanged save fills in the missing spelling in an older config, including escaped colons.
    std::fs::write(&path, text.replace(slash_section, "").replacen(bare_section, &bare_section.replace("https:", "https\\:"), 1)).unwrap();
    let saved = repo.config().unwrap();
    assert_eq!(saved.remote, config.remote); assert_eq!(saved.ssh_key, config.ssh_key); assert_eq!(saved.lfs_ca_info, config.lfs_ca_info);
    repo.configure(&saved).unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().contains(slash_section));

    config.lfs_ca_info = "/tmp/replacement-ca.crt".into(); repo.configure(&config).unwrap();
    let local = repo.repo.config().unwrap().open_level(git2::ConfigLevel::Local).unwrap();
    for key in [bare, slash] { assert_eq!(local.get_string(key).unwrap(), config.lfs_ca_info); }
    config.ssh_key.clear(); config.lfs_ca_info.clear(); repo.configure(&config).unwrap();
    assert!(repo.config().unwrap().ssh_key.is_empty()); assert!(repo.config().unwrap().lfs_ca_info.is_empty());
    for key in [bare, slash] { assert_eq!(local.get_string(key).unwrap_err().code(), git2::ErrorCode::NotFound); }
    let text = std::fs::read_to_string(path).unwrap();
    assert!(!text.contains("passphrase") && !text.contains("token"));
}

#[test]
#[ignore = "local SSH + TLS fixture: python3 tools/harness/git_ssh.py"]
fn ssh_push_clone_pull_with_self_signed_lfs() {
    // This ignored fixture runs alone in its own test process; redirect libgit2's global config to the temporary server directory.
    let config_dir = std::env::var("OTTER_TEST_CONFIG_DIR").unwrap();
    unsafe { git2::opts::set_search_path(git2::ConfigLevel::Global, config_dir).unwrap(); }
    let remote = std::env::var("OTTER_TEST_REMOTE").unwrap();
    let ca = std::env::var("OTTER_TEST_CA").unwrap();
    let key = std::env::var("OTTER_TEST_KEY").unwrap();
    let server = std::env::var("OTTER_TEST_BARE").unwrap();
    let bare = Repository::init_bare(server).unwrap();
    let mut config = Config { name: "SSH Test".into(), email: "ssh@example.invalid".into(), remote, ssh_key: key, lfs_ca_info: ca, ..Default::default() };
    let auth = Auth { ssh_passphrase: "test-key-password".into(), ..Default::default() };
    let source = Library::new(); let mut store = source.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("SSH + TLS")).unwrap();
    std::fs::create_dir_all(source.0.join("Images")).unwrap();
    std::fs::write(source.0.join("Images/photo.png"), b"first picture").unwrap();
    let repo = source.git(); repo.configure(&config).unwrap(); repo.commit("first").unwrap();
    let known_path = PathBuf::from(std::env::var("OTTER_GIT_KNOWN_HOSTS").unwrap());
    let known = std::fs::read(&known_path).unwrap(); std::fs::write(&known_path, "").unwrap();
    assert!(repo.push(&auth).is_err());
    let rejected = Library::new(); assert!(LibraryRepo::clone_configured(&config, &rejected.0, &auth).is_err());
    std::fs::write(&known_path, known).unwrap();
    let mut bad = config.clone(); bad.ssh_key = source.0.join("missing-key").to_string_lossy().into_owned();
    repo.configure(&bad).unwrap(); assert!(repo.push(&auth).is_err());
    repo.configure(&config).unwrap();
    assert!(repo.push(&Auth { ssh_passphrase: "wrong-passphrase".into(), ..Default::default() }).is_err());
    let endpoint = std::env::var("OTTER_TEST_TLS").unwrap();
    let mut tls_config = git2::Config::open(&source.0.join(".git/test-tls-config")).unwrap();
    let tls_check = url::Url::parse(&endpoint).unwrap().join("/tls-check").unwrap();
    let check_tls = |config: &git2::Config, url: &url::Url| transport::http_agent(&Config::default(), config, &tls_check.origin(), url.as_str()).unwrap().get(url.as_str()).call();
    assert!(check_tls(&tls_config, &tls_check).is_err());
    tls_config.set_str("http.sslCAInfo", &config.lfs_ca_info).unwrap();
    check_tls(&tls_config, &tls_check).unwrap();
    let mut wrong_host = tls_check.clone(); wrong_host.set_host(Some("127.0.0.1")).unwrap();
    assert!(check_tls(&tls_config, &wrong_host).is_err());
    repo.configure(&config).unwrap();
    assert!(transport::ca_info(&repo.repo.config().unwrap(), &endpoint).unwrap().is_none());
    let denied = repo.push(&auth).unwrap_err();
    assert!(format!("{denied:#}").contains("403"), "{denied:#}");
    let dir = Path::new(&config.lfs_ca_info).parent().unwrap();
    config.lfs_client_key = dir.join("server.key").to_string_lossy().into_owned();
    assert!(transport::http_agent(&config, &tls_config, &tls_check.origin(), &endpoint).is_err());
    config.lfs_client_cert = dir.join("client.crt").to_string_lossy().into_owned();
    // An explicit bad key must fail even when the matching client.key exists.
    assert!(transport::http_agent(&config, &tls_config, &tls_check.origin(), &endpoint).is_err());
    config.lfs_client_key = dir.join("missing.pem").to_string_lossy().into_owned();
    assert!(transport::http_agent(&config, &tls_config, &tls_check.origin(), &endpoint).is_err());
    config.lfs_client_key.clear();
    repo.configure(&config).unwrap();
    assert_eq!(repo.config().unwrap().lfs_client_cert, config.lfs_client_cert);
    repo.push(&auth).unwrap();
    std::fs::create_dir(dir.join("keys")).unwrap();
    let private_key = dir.join("keys/device identity.pem");
    std::fs::rename(dir.join("client.key"), &private_key).unwrap();
    config.lfs_client_key = private_key.to_string_lossy().into_owned();
    repo.configure(&config).unwrap();
    assert_eq!(repo.config().unwrap().lfs_client_key, config.lfs_client_key);
    let destination = Library::new();
    let cloned = LibraryRepo::clone_configured(&config, &destination.0, &auth).unwrap();
    assert_eq!(destination.store().load(&id).unwrap().title.text, "SSH + TLS");
    assert_eq!(std::fs::read(destination.0.join("Images/photo.png")).unwrap(), b"first picture");
    store.rename(&id, "Updated over SSH").unwrap();
    std::fs::write(source.0.join("Images/photo.png"), b"second picture").unwrap();
    repo.commit("second").unwrap(); repo.push(&auth).unwrap(); cloned.pull(&auth).unwrap();
    assert_eq!(destination.store().load(&id).unwrap().title.text, "Updated over SSH");
    assert_eq!(std::fs::read(destination.0.join("Images/photo.png")).unwrap(), b"second picture");
    let remote_note = store.create_from(&doc("Remote note")).unwrap();
    std::fs::write(source.0.join("Images/remote.png"), b"remote picture").unwrap();
    repo.commit("remote update").unwrap(); repo.push(&auth).unwrap();
    let remote_tip = repo.head_oid();
    std::fs::write(destination.0.join("Images/local.png"), b"local picture ready for upload").unwrap();
    let mut peer = destination.store(); let mut restored = BTreeSet::new();
    // The remote can refuse the ref after both fetching and LFS transfer succeeded.
    let lock = bare.path().join("refs/heads/main.lock"); std::fs::write(&lock, "locked").unwrap();
    let failed = peer.git_commit_and_push("local update", &auth, &mut restored).unwrap();
    assert!(failed.committed && failed.integrated && failed.sync.is_err());
    assert_eq!(bare.refname_to_id("refs/heads/main").unwrap(), remote_tip);
    assert_eq!(peer.load(&remote_note).unwrap().title.text, "Remote note");
    assert_eq!(std::fs::read(destination.0.join("Images/remote.png")).unwrap(), b"remote picture");
    let integrated = cloned.head_oid();
    std::fs::remove_file(lock).unwrap();
    let retry = peer.git_commit_and_push("retry", &auth, &mut restored).unwrap();
    assert!(!retry.committed && !retry.integrated); retry.sync.unwrap();
    assert_eq!(bare.refname_to_id("refs/heads/main").unwrap(), integrated);
    let text = std::fs::read_to_string(cloned.repo.path().join("config")).unwrap();
    assert!(!text.contains("test-key-password") && !text.contains("fixture-token") && !text.contains("device identity.pem"));
}

#[test]
fn trash_is_committed_synced_and_restored_with_original_bytes_and_folders() {
    let server = Library::new(); Repository::init_bare(&server.0).unwrap();
    let first = Library::new(); let mut a = first.store(); a.enable_git().unwrap();
    let folder = a.create_from_in(&doc("Folder"), None).unwrap(); let nested = a.create_from_in(&doc("Nested"), Some(&folder)).unwrap();
    let xml = a.create_from_in(&doc("XML"), Some(&nested)).unwrap();
    let image_note = uuid::Uuid::new_v4().to_string();
    let image = crate::store::write_image(&first.0, &image_note, "test.png", b"keep image").unwrap();
    let note = crate::markdown::parse_file(&format!("# Markdown\n\n![image](../{image})\n"), "Second note", Some(&first.0.join(NOTES)));
    a.import_document(&image_note, &note, None, Some(&nested)).unwrap();
    let bodies: Vec<_> = [(&xml, "xml"), (&image_note, "xml")].into_iter().map(|(id, ext)| (id.clone(), ext, std::fs::read(a.file_path(id).unwrap()).unwrap())).collect();
    configure(&first.git(), &server.0); first.git().commit("initial").unwrap(); first.git().push(&Auth::default()).unwrap();
    let second = Library::new(); LibraryRepo::clone_into(server.0.to_str().unwrap(), &second.0, &Auth::default()).unwrap();
    let mut b = second.store();
    a.delete(&folder).unwrap();
    let repo = first.git();
    let changes = repo.status().unwrap().changes; assert_eq!(changes.len(), 1); assert_eq!(changes[0].path, "metadata.json");
    let commit = repo.commit("move to trash").unwrap().unwrap(); repo.push(&Auth::default()).unwrap();
    let tree = repo.repo.find_commit(Oid::from_str(&commit).unwrap()).unwrap().tree().unwrap();
    for (id, ext, bytes) in &bodies {
        let path = format!("Notes/{id}.{ext}");
        assert_eq!(repo.repo.find_blob(tree.get_path(Path::new(&path)).unwrap().id()).unwrap().content(), bytes);
        assert!(tree.get_path(Path::new(&format!(".otter/trash/{id}.{ext}"))).is_err());
    }
    assert!(b.git_pull(&Auth::default()).unwrap()); assert!(b.list().is_empty()); assert_eq!(b.list_trash()[0].id, folder);
    assert_eq!(b.load_trash(&xml).unwrap().title.text, "XML");
    assert_eq!(b.load_trash(&image_note).unwrap().title.text, "Second note");
    assert!(!b.load_trash(&image_note).unwrap().asset_sources().is_empty());
    for id in [&xml, &image_note] {
        let versions = b.git_versions(id).unwrap(); assert!(!versions.is_empty());
        for version in versions { assert!(b.version_document(id, &version.name).is_ok()); }
    }
    assert!(!b.restore(&folder).unwrap()); assert!(b.list_trash().is_empty());
    for (id, ext, bytes) in &bodies { assert_eq!(std::fs::read(second.0.join(format!("Notes/{id}.{ext}"))).unwrap(), *bytes); }
    assert_eq!(b.list().iter().find(|e| e.id == xml).unwrap().meta.parent.as_deref(), Some(nested.as_str()));
    assert_eq!(std::fs::read(second.0.join(image)).unwrap(), b"keep image");
    configure(&second.git(), &server.0); second.git().commit("restore").unwrap(); second.git().push(&Auth::default()).unwrap();
    assert!(a.git_pull(&Auth::default()).unwrap()); assert!(a.list_trash().is_empty());
    for (id, _, bytes) in bodies { assert_eq!(std::fs::read(a.file_path(&id).unwrap()).unwrap(), bytes); }
}


#[test]
fn clone_and_pull_refuse_unsupported_manifests_and_history_skips_them() {
    let server = Library::new(); let bare = Repository::init_bare(&server.0).unwrap();
    let source = Library::new(); let mut store = source.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("Original")).unwrap();
    let repo = source.git(); configure(&repo, &server.0);
    let initial = repo.commit("initial").unwrap().unwrap();
    let auth = Auth::default(); repo.push(&auth).unwrap();
    bare.set_head("refs/heads/main").unwrap();
    let existing = Library::new();
    let clone = LibraryRepo::clone_into(server.0.to_str().unwrap(), &existing.0, &auth).unwrap();
    let original = std::fs::read(existing.0.join(MANIFEST)).unwrap();

    // Create unsupported commits as an older application would.
    let parent = bare.find_commit(Oid::from_str(&initial).unwrap()).unwrap();
    let current = parent.tree().unwrap();
    let mut manifest = Manifest::parse(&original).unwrap();
    let author = Signature::now("Test", "test@example.invalid").unwrap();
    for version in (1..crate::manifest::VERSION).chain([crate::manifest::VERSION + 1]) {
        manifest.version = version;
        let metadata = bare.blob(&serde_json::to_vec(&manifest).unwrap()).unwrap();
        let mut root = bare.treebuilder(Some(&current)).unwrap();
        root.insert(MANIFEST, metadata, 0o100644).unwrap();
        let tree = bare.find_tree(root.write().unwrap()).unwrap();
        let tip = bare.head().unwrap().peel_to_commit().unwrap();
        let unsupported = bare.commit(Some("refs/heads/main"), &author, &author, "older", &tree, &[&tip]).unwrap();
        let destination = Library::new();
        let result = LibraryRepo::clone_into(server.0.to_str().unwrap(), &destination.0, &auth);
        assert!(result.err().unwrap().to_string().contains("远端文档库格式不兼容"));
        assert!(clone.pull(&auth).unwrap_err().to_string().contains("远端文档库格式不兼容"));
        assert_eq!(clone.status().unwrap().head.as_deref(), Some(initial.as_str()));
        assert_eq!(std::fs::read(existing.0.join(MANIFEST)).unwrap(), original);
        assert!(clone.revision(&unsupported.to_string(), &id).is_err());
    }
    let unsupported = bare.head().unwrap().peel_to_commit().unwrap();
    bare.commit(Some("refs/heads/main"), &author, &author, "current", &current, &[&unsupported]).unwrap();
    assert!(clone.pull(&auth).unwrap());
    let history = clone.history(Some(&id), 10).unwrap();
    assert_eq!(history.iter().map(|c| c.message.as_str()).collect::<Vec<_>>(), ["current", "initial"]);
}

#[test]
fn a_current_worktree_can_commit_on_top_of_older_git_history() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let id = store.create_from(&doc("Current format")).unwrap();
    let server = Library::new(); Repository::init_bare(&server.0).unwrap();
    let repo = lib.git(); configure(&repo, &server.0);
    repo.commit("initial").unwrap();
    let head = repo.repo.head().unwrap().peel_to_commit().unwrap();
    let tree = head.tree().unwrap();
    let mut manifest = Manifest::parse(&std::fs::read(lib.0.join(MANIFEST)).unwrap()).unwrap();
    manifest.version = crate::manifest::VERSION - 1;
    let mut builder = repo.repo.treebuilder(Some(&tree)).unwrap();
    builder.insert(MANIFEST, repo.repo.blob(&serde_json::to_vec_pretty(&manifest).unwrap()).unwrap(), 0o100644).unwrap();
    let previous = repo.repo.find_tree(builder.write().unwrap()).unwrap();
    let author = Signature::now("Test", "test@example.invalid").unwrap();
    let old = repo.repo.commit(Some("HEAD"), &author, &author, "previous format", &previous, &[&head]).unwrap();
    let mut index = repo.repo.index().unwrap(); index.read_tree(&previous).unwrap(); index.write().unwrap();

    let commit = store.git_commit("publish current worktree").unwrap().unwrap();
    assert!(repo.revision(&old.to_string(), &id).is_err());
    assert!(repo.revision(&commit, &id).unwrap().contains("Current format"));
    let page = repo.history_page(&commit, 0, 1, || true).unwrap();
    assert!(page.entries[0].range.parent_id().is_none());
    assert_eq!(page.next, Some(2));
    let page = repo.history_page(&commit, 2, 1, || true).unwrap();
    assert_eq!(page.entries[0].commit.message, "initial");
    assert!(page.next.is_none());
    repo.push(&Auth::default()).unwrap();
    let cloned = Library::new(); LibraryRepo::clone_into(server.0.to_str().unwrap(), &cloned.0, &Auth::default()).unwrap();
    assert_eq!(cloned.store().load(&id).unwrap().title.text, "Current format");
}

#[path = "merge_tests.rs"] mod merge_tests;

#[test]
fn upgrade_v5_keeps_git_history_and_allows_a_normal_v6_commit() {
    let lib = Library::new();
    let mut store = lib.store();
    let id = store.create_from(&doc("Existing note")).unwrap();
    store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let mut old = Manifest::parse(&std::fs::read(lib.0.join(MANIFEST)).unwrap()).unwrap();
    old.version = 5;
    std::fs::write(lib.0.join("quiet.json"), serde_json::to_vec(&old).unwrap()).unwrap();
    std::fs::remove_file(lib.0.join(MANIFEST)).unwrap();
    std::fs::write(lib.0.join(".gitignore"), ".quiet/\n/custom\n").unwrap();
    let mut index = repo.repo.index().unwrap();
    for path in ["quiet.json", ".gitattributes", ".gitignore", &format!("Notes/{id}.xml")] { index.add_path(Path::new(path)).unwrap(); }
    index.write().unwrap();
    let tree = repo.repo.find_tree(index.write_tree().unwrap()).unwrap();
    let author = Signature::now("Test", "test@example.invalid").unwrap();
    let original = repo.repo.commit(Some("HEAD"), &author, &author, "v5", &tree, &[]).unwrap();
    ManifestUpgrade::QuietV5.apply(&lib.0).unwrap();
    let mut store = Store::open_library_at(lib.0.clone()).unwrap();
    assert!(store.warnings.is_empty(), "{:?}", store.warnings);
    let repo = lib.git();
    assert_eq!(repo.repo.head().unwrap().target(), Some(original));
    assert!(repo.history(None, 10).unwrap().is_empty());
    assert!(repo.repo.status_should_ignore(Path::new(".otter/quiet.json.bak")).unwrap());
    assert!(std::fs::read_to_string(lib.0.join(".gitignore")).unwrap().contains("/custom"));
    let changes = repo.status().unwrap().changes;
    assert!(changes.iter().any(|c| c.path == "quiet.json" && c.kind == 'D' && c.discard.is_none()));
    assert!(changes.iter().any(|c| c.path == MANIFEST && c.kind == 'A'));
    assert!(store.git_discard("quiet.json").is_err());
    assert!(!lib.0.join("quiet.json").exists());
    store.git_commit("Upgrade to v6").unwrap().unwrap();
    let head = repo.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.parent_id(0).unwrap(), original);
    assert!(head.tree().unwrap().get_name("quiet.json").is_none());
    assert_eq!(repo.history(None, 10).unwrap().len(), 1);
    assert!(repo.status().unwrap().changes.is_empty());
}

#[test]
fn unstage_treats_brackets_as_literal_in_added_and_modified_files() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let id = store.create_from(&doc("Invoices")).unwrap();
    repo.commit("initial").unwrap();
    let paths = ["invoice[1].pdf", "invoice1.pdf"].map(|name| {
        let raw = lib.0.join(name);
        std::fs::write(&raw, b"invoice").unwrap();
        crate::store::copy_attachment(&lib.0, &id, &raw).unwrap()
    });
    for bytes in [b"invoice", b"changed"] {
        for path in &paths { std::fs::write(lib.0.join(path), bytes).unwrap(); }
        store.git_stage_all(true).unwrap();
        store.git_stage(&paths[0], false).unwrap();
        let changes = repo.status().unwrap().changes;
        for (i, path) in paths.iter().enumerate() {
            let change = changes.iter().find(|c| c.path == *path).unwrap();
            assert_eq!((change.staged, change.unstaged), (i == 1, i == 0));
            assert_eq!(std::fs::read(lib.0.join(path)).unwrap(), bytes);
        }
        repo.commit("save both").unwrap();
    }
}

#[test]
fn working_preview_reads_old_image_from_lfs_after_replacement_and_purge() {
    let lib = Library::new(); let mut store = lib.store(); store.enable_git().unwrap();
    let repo = lib.git(); configure(&repo, &Library::new().0);
    let id = store.create_from(&doc("Picture")).unwrap();
    let path = crate::store::write_image(&lib.0, &id, "thumb.png", b"original").unwrap();
    let note = crate::docxml::parse(&format!(r#"<title>Picture</title><img path="{path}"/>"#)).unwrap();
    store.save(&id, &note).unwrap();
    repo.commit("initial").unwrap();
    std::fs::write(lib.0.join(&path), b"modified").unwrap();
    for purge in [false, true] {
        if purge {
            store.delete(&id).unwrap();
            store.permanently_delete(&id).unwrap();
        }
        let diff = repo.change_preview(&format!("Notes/{id}.xml")).unwrap().formatted.unwrap();
        assert_eq!(std::fs::read(lib.0.join(&diff.old.asset_sources()[0])).unwrap(), b"original");
        if !purge { assert_eq!(diff.new.asset_sources(), std::slice::from_ref(&path)); }
        assert!(diff.into_rows().any(|r| r.kind == crate::diff::Kind::Removed));
    }
}
