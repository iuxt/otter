use super::*;
use crate::model::{Block, BlockKind};
use std::{fs, sync::Arc};

struct Pair { server: Library, first: Library, second: Library, id: String }

impl Pair {
    fn new() -> Self {
        let server = Library::new(); Repository::init_bare(&server.0).unwrap();
        let first = Library::new(); let mut a = first.store(); a.enable_git().unwrap();
        let mut note = doc("Plan");
        note.blocks = ["one", "two", "three", "four"].map(Block::text).into();
        let id = a.create_from(&note).unwrap();
        let drawing = Store::save_drawing(&first.0, &id, b"original", 400, 200).unwrap();
        note.blocks.push(Block::new(BlockKind::Drawing(drawing), RichText::default()));
        a.save(&id, &note).unwrap();
        configure(&first.git(), &server.0); first.git().commit("base").unwrap(); first.git().push(&Auth::default()).unwrap();
        let second = Library::new();
        LibraryRepo::clone_into(server.0.to_str().unwrap(), &second.0, &Auth::default()).unwrap();
        configure(&second.git(), &server.0);
        Self { server, first, second, id }
    }

    fn publish(&self) {
        self.first.git().commit("remote").unwrap().unwrap();
        self.first.git().push(&Auth::default()).unwrap();
    }

    fn plan(&self) -> Arc<MergePlan> {
        let auth = Auth::default();
        self.publish();
        self.second.git().commit("local").unwrap().unwrap();
        let head = self.second.git().head_oid();
        let PullResult::Review(plan) = self.second.store().git_pull_or_plan(&auth).unwrap() else { panic!("expected a merge") };
        assert_eq!(head, self.second.git().head_oid());
        let status = self.second.git().status().unwrap();
        assert!(plan.matches(&status) && status.changes.is_empty());
        plan
    }

    fn edit(&self, lib: &Library, from: &str, to: &str) {
        let path = lib.0.join(format!("Notes/{}.xml", self.id));
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains(from));
        fs::write(path, contents.replace(from, to)).unwrap();
    }
}

#[test]
fn prepared_pull_does_not_change_notes_or_overwrite_later_saves() {
    let p = Pair::new();
    p.edit(&p.first, "one", "remote");
    p.publish();
    let repo = p.second.git();
    let head = repo.head_oid();
    let mut store = p.second.store();
    let PullPlan::Apply(update) = repo.prepare_manual_pull(&Auth::default()).unwrap() else { panic!() };
    assert_eq!(repo.head_oid(), head);
    let mut note = store.load(&p.id).unwrap();
    assert_eq!(note.blocks[0].text.text, "one");
    note.blocks[1].text = RichText::plain("saved during pull");
    store.save(&p.id, &note).unwrap();
    assert!(store.git_apply_update(&update).is_err());
    assert_eq!(repo.head_oid(), head);
    assert_eq!(store.load(&p.id).unwrap().plain_text(), "one\nsaved during pull\nthree\nfour");
    assert!(matches!(store.git_pull_or_plan(&Auth::default()).unwrap(), PullResult::Updated(true)));
    assert_eq!(store.load(&p.id).unwrap().plain_text(), "remote\nsaved during pull\nthree\nfour");
}

#[test]
fn prepared_merge_rechecks_index_before_updating_the_branch() {
    let p = Pair::new();
    p.edit(&p.first, "one", "remote");
    p.edit(&p.second, "two", "local");
    let plan = p.plan();
    let repo = p.second.git();
    let head = repo.head_oid();
    let update = repo.prepare_merge(&plan, &[], "merge", &Auth::default()).unwrap();
    assert_eq!(repo.head_oid(), head);
    let path = format!("Notes/{}.xml", p.id);
    p.edit(&p.second, "three", "staged");
    repo.stage(&path).unwrap();
    p.edit(&p.second, "staged", "three");
    assert!(p.second.store().git_apply_update(&update).is_err());
    assert_eq!(repo.head_oid(), head);
    assert!(repo.status().unwrap().changes.iter().any(|c| c.path == path && c.staged && c.unstaged));
}

#[test]
fn disjoint_edits_are_combined_in_one_local_merge_commit() {
    let p = Pair::new();
    p.edit(&p.first, "one", "remote");
    p.edit(&p.second, "two", "local");
    let plan = p.plan();
    assert!(plan.conflicts().is_empty());
    let repo = p.second.git();
    let before = repo.head_oid();
    let mut store = p.second.store();
    store.git_merge(&plan, &[], "merge", &Auth::default()).unwrap();
    assert_eq!(store.load(&p.id).unwrap().plain_text(), "remote\nlocal\nthree\nfour");
    let head = repo.repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(head.parent_id(0).unwrap(), before);
    assert_eq!(head.parent_id(1).unwrap(), p.first.git().head_oid());
    assert_eq!(Repository::open_bare(&p.server.0).unwrap().refname_to_id("refs/heads/main").unwrap(), head.parent_id(1).unwrap());
    assert!(repo.status().unwrap().changes.is_empty());
    repo.push(&Auth::default()).unwrap();
    assert!(p.first.store().git_pull(&Auth::default()).unwrap());
}

#[test]
fn mixed_resolutions_preserve_other_edits_and_reject_stale_plans() {
    let p = Pair::new();
    p.first.store().rename(&p.id, "Remote title").unwrap();
    p.second.store().rename(&p.id, "Local title").unwrap();
    p.edit(&p.first, "one", "remote");
    p.edit(&p.first, "three", "remote 3");
    p.edit(&p.second, "one", "local");
    p.edit(&p.second, "three", "local 3");
    p.edit(&p.second, "four", "local 4");
    let plan = p.plan();
    assert_eq!(plan.conflicts().iter().map(|c| c.kind).collect::<Vec<_>>(), [MergeKind::Title, MergeKind::Body, MergeKind::Body]);
    let choices = [MergeChoice::Remote, MergeChoice::Edit("手动 <&> 处理".into()), MergeChoice::Both];
    let mut store = p.second.store();
    let auth = Auth::default();
    assert!(store.git_merge(&plan, &[], "merge", &auth).is_err());
    p.edit(&p.second, "local 4", "dirty");
    assert!(store.git_merge(&plan, &choices, "merge", &auth).is_err());
    p.edit(&p.second, "dirty", "local 4");
    store.git_merge(&plan, &choices, "merge", &auth).unwrap();
    let doc = store.load(&p.id).unwrap();
    assert_eq!(doc.title.text, "Remote title");
    assert_eq!(doc.plain_text(), "手动 <&> 处理\ntwo\nlocal 3\nremote 3\nlocal 4");
    assert!(store.git_merge(&plan, &choices, "again", &auth).is_err());
}

#[test]
fn editing_a_remote_choice_preserves_its_heading_and_marks() {
    let p = Pair::new();
    let mut remote = p.first.store();
    let mut note = remote.load(&p.id).unwrap();
    let mut text = RichText::default();
    text.push("REMOTE", crate::model::Marks { bold: true, ..Default::default() });
    note.blocks[0] = Block::new(BlockKind::Heading { level: 1, seq_auto: false }, text);
    remote.save(&p.id, &note).unwrap();
    p.edit(&p.second, "one", "local");
    let plan = p.plan();
    let first = MergeChoice::edited(Some(&MergeChoice::Remote), "REMOTE!".into());
    let next = MergeChoice::edited(Some(&first), "REMOTE!!".into());
    let mut store = p.second.store();
    store.git_merge(&plan, &[next], "edit remote", &Auth::default()).unwrap();
    let merged = store.load(&p.id).unwrap();
    assert_eq!(merged.blocks[0].kind, note.blocks[0].kind);
    assert_eq!(merged.blocks[0].text.text, "REMOTE!!");
    assert!(merged.blocks[0].text.marks_at(8).bold);
}

#[test]
fn both_purges_the_original_and_copies_the_trashed_note_on_either_side() {
    for purge_remote in [false, true] {
        let p = Pair::new();
        p.first.store().delete(&p.id).unwrap();
        p.second.store().delete(&p.id).unwrap();
        let purged = if purge_remote { &p.first } else { &p.second };
        purged.store().permanently_delete(&p.id).unwrap();
        let plan = p.plan();
        let mut store = p.second.store();
        store.git_merge(&plan, &[MergeChoice::Both], "copy", &Auth::default()).unwrap();
        assert!(store.list_trash().is_empty());
        let active = store.list();
        assert_eq!(active.len(), 1);
        let copy = &active[0].id;
        assert_ne!(copy, &p.id);
        let doc = store.load(copy).unwrap();
        assert_eq!(doc.plain_text(), "one\ntwo\nthree\nfour");
        let asset = &doc.asset_sources()[0];
        assert_eq!(crate::store::explicit_owner(asset), Some(copy.as_str()));
        assert_eq!(fs::read(p.second.0.join(asset)).unwrap(), b"original");
        assert!(p.second.git().status().unwrap().changes.is_empty());
    }
}

#[test]
fn modified_vs_trash_can_save_an_independent_copy() {
    let p = Pair::new();
    p.first.store().delete(&p.id).unwrap();
    p.edit(&p.second, "one", "preserved");
    let plan = p.plan();
    assert_eq!(plan.conflicts()[0].kind, MergeKind::Deletion);
    let mut store = p.second.store();
    store.git_merge(&plan, &[MergeChoice::Both], "copy", &Auth::default()).unwrap();
    assert!(store.trash_meta(&p.id).is_some());
    let id = store.list()[0].id.clone();
    assert_ne!(id, p.id);
    let copy = store.load(&id).unwrap();
    assert!(copy.plain_text().contains("preserved"));
    assert_eq!(crate::store::explicit_owner(&copy.asset_sources()[0]), Some(id.as_str()));
    assert!(p.second.git().status().unwrap().changes.is_empty());
}

#[test]
fn drawing_conflict_keeps_both_lfs_objects_and_checks_remote_tip() {
    let p = Pair::new();
    let path = &p.first.store().load(&p.id).unwrap().asset_sources()[0];
    fs::write(p.first.0.join(path), b"remote").unwrap();
    fs::write(p.second.0.join(path), b"local").unwrap();
    let plan = p.plan();
    assert_eq!(plan.conflicts()[0].kind, MergeKind::Drawing);
    let auth = Auth::default();
    let mut store = p.second.store();
    p.first.store().rename(&p.id, "Later").unwrap();
    p.first.git().commit("later").unwrap(); p.first.git().push(&auth).unwrap();
    assert!(store.git_merge(&plan, &[MergeChoice::Both], "stale", &auth).is_err());
    assert_eq!(fs::read(p.second.0.join(path)).unwrap(), b"local");
    let PullResult::Review(plan) = store.git_pull_or_plan(&auth).unwrap() else { panic!() };
    store.git_merge(&plan, &[MergeChoice::Both], "keep both", &auth).unwrap();
    let sources = store.load(&p.id).unwrap().asset_sources();
    assert_eq!(sources.len(), 2);
    assert_eq!(fs::read(p.second.0.join(&sources[0])).unwrap(), b"local");
    assert_eq!(fs::read(p.second.0.join(&sources[1])).unwrap(), b"remote");
    assert!(p.second.git().status().unwrap().changes.is_empty());
}

#[test]
fn merged_tree_detects_cycles_and_allows_another_parent() {
    let p = Pair::new();
    let auth = Auth::default();
    let mut a = p.first.store();
    let second = a.create_from(&doc("Second")).unwrap();
    let third = a.create_from(&doc("Third")).unwrap();
    a.git_commit("more notes").unwrap(); p.first.git().push(&auth).unwrap();
    let mut b = p.second.store(); b.git_pull(&auth).unwrap();
    a.set_parent(&p.id, Some(&second)).unwrap();
    b.set_parent(&second, Some(&p.id)).unwrap();
    let plan = p.plan();
    assert_eq!(plan.conflicts().len(), 2);
    assert!(plan.conflicts().iter().all(|c| c.kind == MergeKind::Parent));
    let choose = |parent: &str| plan.conflicts().iter().map(|c| if c.id == second {
        MergeChoice::Parent(Some(parent.into()))
    } else { MergeChoice::Remote }).collect::<Vec<_>>();
    assert!(b.git_merge(&plan, &choose(&p.id), "cycle", &auth).is_err());
    b.git_merge(&plan, &choose(&third), "move", &auth).unwrap();
    let manifest = Manifest::parse(&fs::read(p.second.0.join(MANIFEST)).unwrap()).unwrap();
    assert_eq!(manifest.index()[&second].parent.as_ref(), Some(&third));
    assert_eq!(manifest.index()[&p.id].parent.as_ref(), Some(&second));
}

#[test]
fn concurrent_insertions_and_deleted_paragraphs_are_separate_choices() {
    let p = Pair::new();
    p.edit(&p.first, "<p>one</p>", "<p>remote</p>\n<p>one</p>");
    p.edit(&p.second, "<p>one</p>", "<p>local</p>\n<p>one</p>");
    p.edit(&p.first, "<p>three</p>", "");
    p.edit(&p.second, "three", "changed");
    let plan = p.plan();
    assert_eq!(plan.conflicts().len(), 2);
    assert!(plan.conflicts()[1].remote.deleted);
    let mut store = p.second.store();
    store.git_merge(&plan, &[MergeChoice::Both, MergeChoice::Remote], "insert and remove", &Auth::default()).unwrap();
    assert_eq!(store.load(&p.id).unwrap().plain_text(), "local\nremote\none\ntwo\nfour");
}

#[test]
fn a_new_child_of_a_trashed_parent_can_be_relocated() {
    let p = Pair::new();
    p.first.store().delete(&p.id).unwrap();
    let mut store = p.second.store();
    let child = store.create_from_in(&doc("Child"), Some(&p.id)).unwrap();
    let plan = p.plan();
    assert_eq!(plan.conflicts().len(), 1);
    assert_eq!(plan.conflicts()[0].kind, MergeKind::Parent);
    store.git_merge(&plan, &[MergeChoice::Parent(None)], "move to root", &Auth::default()).unwrap();
    assert!(store.trash_meta(&p.id).is_some());
    assert_eq!(store.load(&child).unwrap().title.text, "Child");
}

#[test]
fn retaining_a_changed_image_block_restores_its_deleted_asset() {
    let p = Pair::new();
    let auth = Auth::default();
    let path = format!("Images/{}/cover.png", p.id);
    let file = p.first.0.join(&path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, b"image bytes").unwrap();
    let block = format!(r#"<img path="{path}" caption="Before"/>"#);
    p.edit(&p.first, "<p>two</p>", &block);
    p.first.git().commit("add image").unwrap(); p.first.git().push(&auth).unwrap();
    let mut store = p.second.store();
    store.git_pull(&auth).unwrap();
    p.edit(&p.first, "Before", "New caption");
    p.edit(&p.second, &block, "");
    fs::remove_file(p.second.0.join(&path)).unwrap();
    let plan = p.plan();
    assert_eq!(plan.conflicts().len(), 1);
    assert!(plan.conflicts()[0].local.deleted);
    store.git_merge(&plan, &[MergeChoice::Remote], "keep image", &auth).unwrap();
    assert_eq!(fs::read(p.second.0.join(&path)).unwrap(), b"image bytes");
    assert!(store.load(&p.id).unwrap().asset_sources().contains(&path));
    assert!(p.second.git().status().unwrap().changes.is_empty());
}

#[test]
fn pull_combines_independent_edits_and_preserves_partial_staging() {
    let p = Pair::new();
    let repo = p.second.git();
    let path = format!("Notes/{}.xml", p.id);
    p.edit(&p.second, "one", "staged");
    repo.stage(&path).unwrap();
    p.edit(&p.second, "two", "draft");
    p.edit(&p.first, "three", "remote");
    p.publish();
    let mut store = p.second.store();
    assert!(matches!(store.git_pull_or_plan(&Auth::default()).unwrap(), PullResult::Updated(true)));
    assert_eq!(store.load(&p.id).unwrap().plain_text(), "staged\ndraft\nremote\nfour");
    assert_eq!(repo.head_oid(), p.first.git().head_oid());
    let status = repo.status().unwrap();
    assert_eq!((status.ahead, status.behind), (0, 0));
    assert!(status.changes.iter().any(|c| c.path == path && c.staged && c.unstaged));
    store.git_discard(&path).unwrap();
    assert_eq!(store.load(&p.id).unwrap().plain_text(), "staged\ntwo\nremote\nfour");
}

#[test]
fn pull_keeps_local_new_notes_and_remote_changes_in_the_shared_manifest() {
    let p = Pair::new();
    let mut store = p.second.store();
    let local = store.create_from(&doc("Draft")).unwrap();
    let remote = p.first.store().create_from(&doc("Incoming")).unwrap();
    p.publish();
    assert!(store.git_pull(&Auth::default()).unwrap());
    assert_eq!(store.load(&local).unwrap().title.text, "Draft");
    assert_eq!(store.load(&remote).unwrap().title.text, "Incoming");
    let repo = p.second.git();
    assert_eq!(repo.head_oid(), p.first.git().head_oid());
    let status = repo.status().unwrap();
    assert!(status.changes.iter().all(|c| !c.staged));
    assert!(status.changes.iter().any(|c| c.path == format!("Notes/{local}.xml")));
    assert!(!repo.revision_paths(&repo.head_oid().to_string()).unwrap().contains_key(&local));
}

#[test]
fn draft_conflicts_require_review_without_committing_or_overwriting_later_edits() {
    let p = Pair::new();
    let repo = p.second.git();
    let auth = Auth::default();
    p.edit(&p.first, "one", "remote");
    p.edit(&p.second, "one", "draft");
    p.publish();
    let head = repo.head_oid();
    let local = repo.local_trees().unwrap();
    let mut store = p.second.store();
    assert!(store.git_pull(&auth).is_err());
    let PullResult::Review(plan) = store.git_pull_or_plan(&auth).unwrap() else { panic!() };
    assert!(plan.is_draft() && plan.matches(&repo.status().unwrap()));
    assert_eq!(plan.conflicts().len(), 1);
    assert_eq!(repo.head_oid(), head);
    assert_eq!(repo.local_trees().unwrap(), local);
    p.edit(&p.second, "two", "later");
    assert!(!plan.matches(&repo.status().unwrap()));
    assert!(store.git_merge(&plan, &[MergeChoice::Both], "", &auth).is_err());
    assert_eq!(store.load(&p.id).unwrap().plain_text(), "draft\nlater\nthree\nfour");
    let PullResult::Review(plan) = store.git_pull_or_plan(&auth).unwrap() else { panic!() };
    store.git_merge(&plan, &[MergeChoice::Both], "", &auth).unwrap();
    assert_eq!(store.load(&p.id).unwrap().plain_text(), "draft\nremote\nlater\nthree\nfour");
    assert_eq!(repo.head_oid(), p.first.git().head_oid());
    assert_eq!(repo.index_tree().unwrap().id(), repo.repo.head().unwrap().peel_to_tree().unwrap().id());
}

#[test]
fn pull_can_keep_both_uncommitted_and_remote_drawings() {
    let p = Pair::new();
    let path = &p.first.store().load(&p.id).unwrap().asset_sources()[0];
    fs::write(p.first.0.join(path), b"remote").unwrap();
    fs::write(p.second.0.join(path), b"draft").unwrap();
    p.publish();
    let auth = Auth::default();
    let mut store = p.second.store();
    let PullResult::Review(plan) = store.git_pull_or_plan(&auth).unwrap() else { panic!() };
    assert!(plan.is_draft());
    store.git_merge(&plan, &[MergeChoice::Both], "", &auth).unwrap();
    let sources = store.load(&p.id).unwrap().asset_sources();
    assert_eq!(sources.len(), 2);
    assert_eq!(fs::read(p.second.0.join(&sources[0])).unwrap(), b"draft");
    assert_eq!(fs::read(p.second.0.join(&sources[1])).unwrap(), b"remote");
    assert_eq!(p.second.git().head_oid(), p.first.git().head_oid());
}

#[test]
fn divergent_pull_keeps_uncommitted_edits_out_of_the_merge_commit() {
    let p = Pair::new();
    p.edit(&p.first, "one", "remote");
    p.publish();
    p.edit(&p.second, "two", "committed");
    let repo = p.second.git();
    repo.commit("local").unwrap();
    p.edit(&p.second, "three", "draft");
    let auth = Auth::default();
    let mut store = p.second.store();
    let PullResult::Review(plan) = store.git_pull_or_plan(&auth).unwrap() else { panic!() };
    assert!(!plan.is_draft() && plan.matches(&repo.status().unwrap()));
    store.git_merge(&plan, &[], "merge", &auth).unwrap();
    assert_eq!(store.load(&p.id).unwrap().plain_text(), "remote\ncommitted\ndraft\nfour");
    store.git_discard(&format!("Notes/{}.xml", p.id)).unwrap();
    assert_eq!(store.load(&p.id).unwrap().plain_text(), "remote\ncommitted\nthree\nfour");
    assert!(repo.status().unwrap().changes.is_empty());
}

#[test]
fn staged_conflicts_preserve_both_local_versions_until_review() {
    let p = Pair::new();
    let auth = Auth::default();
    p.edit(&p.first, "one", "remote");
    p.publish();
    p.edit(&p.second, "one", "staged");
    let repo = p.second.git();
    repo.stage_all().unwrap();
    let mut store = p.second.store();
    let PullResult::Review(plan) = store.git_pull_or_plan(&auth).unwrap() else { panic!() };
    repo.unstage_all().unwrap();
    assert!(!plan.matches(&repo.status().unwrap()));
    assert!(store.git_merge(&plan, &[MergeChoice::Local], "", &auth).is_err());
    repo.stage_all().unwrap();
    p.edit(&p.second, "staged", "later");
    let before = (repo.head_oid(), repo.local_trees().unwrap());
    assert!(store.git_pull_or_plan(&auth).err().unwrap().to_string().contains("暂存区与远端冲突"));
    assert_eq!((repo.head_oid(), repo.local_trees().unwrap()), before);
    p.edit(&p.second, "later", "staged");
    store.git_merge(&plan, &[MergeChoice::Local], "", &auth).unwrap();
    assert_eq!(repo.head_oid(), p.first.git().head_oid());
    let status = repo.status().unwrap();
    assert_eq!(status.changes.len(), 1);
    assert!(status.changes[0].staged && !status.changes[0].unstaged);
}

#[test]
fn automatic_pull_preserves_staged_and_unstaged_edits_and_checks_for_later_staging() {
    let p = Pair::new();
    let auth = Auth::default();
    let repo = p.second.git();
    repo.update_settings(|c| c.auto_pull_minutes = 1).unwrap();
    p.edit(&p.first, "three", "remote");
    p.publish();
    p.edit(&p.second, "one", "staged");
    let mut store = p.second.store();
    let pending = repo.prepare_auto_pull(&auth).unwrap().unwrap();
    repo.stage_all().unwrap();
    assert!(!store.git_apply_auto_pull(pending).unwrap());
    p.edit(&p.second, "two", "draft");
    let pending = repo.prepare_auto_pull(&auth).unwrap().unwrap();
    assert!(store.git_apply_auto_pull(pending).unwrap());
    assert_eq!(repo.head_oid(), p.first.git().head_oid());
    assert_eq!(store.load(&p.id).unwrap().plain_text(), "staged\ndraft\nremote\nfour");
    let path = format!("Notes/{}.xml", p.id);
    assert!(repo.status().unwrap().changes.iter().any(|c| c.path == path && c.staged && c.unstaged));
    store.git_discard(&path).unwrap();
    assert_eq!(store.load(&p.id).unwrap().plain_text(), "staged\ntwo\nremote\nfour");
    assert!(repo.prepare_auto_pull(&auth).unwrap().is_none());
}

#[test]
fn automatic_conflict_leaves_drafts_for_manual_resolution() {
    let p = Pair::new();
    let auth = Auth::default();
    let repo = p.second.git();
    repo.update_settings(|c| c.auto_pull_minutes = 1).unwrap();
    p.edit(&p.first, "one", "remote");
    p.publish();
    p.edit(&p.second, "one", "local");
    let mut store = p.second.store();
    let before = (repo.head_oid(), repo.local_trees().unwrap());
    let pending = repo.prepare_auto_pull(&auth).unwrap().unwrap();
    assert!(matches!(store.git_apply_auto_pull(pending).unwrap_err().downcast_ref(), Some(DraftConflict::Working)));
    assert_eq!((repo.head_oid(), repo.local_trees().unwrap()), before);
    let PullResult::Review(plan) = store.git_pull_or_plan(&auth).unwrap() else { panic!() };
    assert!(plan.is_draft() && plan.matches(&repo.status().unwrap()));
    store.git_merge(&plan, &[MergeChoice::Both], "", &auth).unwrap();
    assert_eq!(store.load(&p.id).unwrap().plain_text(), "local\nremote\ntwo\nthree\nfour");
    assert_eq!(repo.head_oid(), p.first.git().head_oid());
}

#[test]
fn automatic_pull_reports_conflicting_partial_staging_without_changing_either_version() {
    let p = Pair::new();
    let repo = p.second.git();
    repo.update_settings(|c| c.auto_pull_minutes = 1).unwrap();
    p.edit(&p.first, "one", "remote");
    p.publish();
    p.edit(&p.second, "one", "staged");
    repo.stage_all().unwrap();
    p.edit(&p.second, "staged", "draft");
    let before = (repo.head_oid(), repo.local_trees().unwrap());
    let pending = repo.prepare_auto_pull(&Auth::default()).unwrap().unwrap();
    let error = p.second.store().git_apply_auto_pull(pending).unwrap_err();
    assert!(matches!(error.downcast_ref(), Some(DraftConflict::Staged)));
    assert_eq!((repo.head_oid(), repo.local_trees().unwrap()), before);
}

#[test]
fn removing_a_drawing_conflicts_with_a_source_only_edit() {
    for (remote_removes, remove_file, keep) in [(true, false, true), (false, true, true), (true, true, false)] {
        let p = Pair::new();
        let (removed, edited) = if remote_removes { (&p.first, &p.second) } else { (&p.second, &p.first) };
        let mut s = removed.store();
        let mut doc = s.load(&p.id).unwrap();
        let path = &doc.asset_sources()[0];
        doc.blocks.pop();
        doc.blocks[0] = Block::text("independent change");
        s.save(&p.id, &doc).unwrap();
        if remove_file { fs::remove_file(removed.0.join(path)).unwrap(); }
        fs::write(edited.0.join(path), b"new scene").unwrap();
        let auth = Auth::default();
        let mut store = p.second.store();
        let plan = if remote_removes {
            p.publish();
            let PullResult::Review(plan) = store.git_pull_or_plan(&auth).unwrap() else { panic!("drawing edit lost") };
            assert!(plan.is_draft());
            assert_eq!(fs::read(p.second.0.join(path)).unwrap(), b"new scene");
            assert_eq!(store.load(&p.id).unwrap().asset_sources(), std::slice::from_ref(path));
            plan
        } else { p.plan() };
        assert_eq!(plan.conflicts().len(), 1);
        let c = &plan.conflicts()[0];
        assert_eq!(c.kind, MergeKind::Body);
        assert_eq!((c.remote.deleted, c.local.deleted), (remote_removes, !remote_removes));
        let choice = if keep == remote_removes { MergeChoice::Local } else { MergeChoice::Remote };
        store.git_merge(&plan, &[choice], "resolve drawing", &auth).unwrap();
        let merged = store.load(&p.id).unwrap();
        assert_eq!(merged.blocks[0].text.text, "independent change");
        if keep {
            assert_eq!(merged.asset_sources(), std::slice::from_ref(path));
            assert_eq!(fs::read(p.second.0.join(path)).unwrap(), b"new scene");
        } else {
            assert!(merged.asset_sources().is_empty());
            assert!(!p.second.0.join(path).exists());
        }
    }
}

#[test]
fn commit_and_push_stops_before_replaying_a_removed_drawing() {
    let p = Pair::new();
    let mut first = p.first.store();
    let mut doc = first.load(&p.id).unwrap();
    let path = &doc.asset_sources()[0];
    doc.blocks.pop();
    first.save(&p.id, &doc).unwrap();
    p.publish();
    fs::write(p.second.0.join(path), b"draft").unwrap();
    let mut store = p.second.store();
    let result = store.git_commit_and_push("edited drawing", &Auth::default(), &mut BTreeSet::new()).unwrap();
    assert!(result.committed && !result.integrated && result.sync.is_err());
    assert_eq!(store.load(&p.id).unwrap().asset_sources(), std::slice::from_ref(path));
    assert_eq!(fs::read(p.second.0.join(path)).unwrap(), b"draft");
}

#[test]
fn pull_moves_local_snapshots_with_remote_trash_and_restore() {
    let p = Pair::new();
    let mut first = p.first.store();
    let mut store = p.second.store();
    store.save_version_now(&p.id).unwrap();
    let name = store.versions(&p.id)[0].name.clone();
    for trash in [true, false] {
        if trash { first.delete(&p.id).unwrap(); } else { first.restore(&p.id).unwrap(); }
        p.publish();
        assert!(store.git_pull(&Auth::default()).unwrap());
        assert_eq!(!store.list_trash().is_empty(), trash);
        assert_eq!(store.versions(&p.id)[0].name, name);
        assert_eq!(store.version_document(&p.id, &name).unwrap().title.text, "Plan");
    }
}

#[test]
fn drawing_delete_choices_survive_moves_and_preserve_adjacent_edits() {
    for (moved, keep, remove_file) in [(false, true, false), (false, false, false), (true, true, true), (true, false, true), (true, false, false)] {
        let p = Pair::new();
        let mut remote = p.first.store();
        let mut local = p.second.store();
        let mut doc = remote.load(&p.id).unwrap();
        let path = &doc.asset_sources()[0];
        doc.blocks.pop();
        doc.blocks.last_mut().unwrap().text = RichText::plain("four remote");
        remote.save(&p.id, &doc).unwrap();
        if remove_file { fs::remove_file(p.first.0.join(path)).unwrap(); }
        p.publish();
        let mut doc = local.load(&p.id).unwrap();
        if moved {
            doc.blocks.rotate_right(1);
            // Isolate the move from a timestamp change in metadata.json.
            fs::write(local.file_path(&p.id).unwrap(), crate::docxml::serialize(&doc)).unwrap();
        }
        fs::write(p.second.0.join(path), b"new scene").unwrap();
        let auth = Auth::default();
        let PullResult::Review(plan) = local.git_pull_or_plan(&auth).unwrap() else { panic!("expected drawing review") };
        assert_eq!(plan.conflicts().len(), 1);
        let c = &plan.conflicts()[0];
        assert!(c.remote.deleted && !c.both && !c.editable);
        assert!(matches!(c.local.blocks.as_slice(), [Block { kind: BlockKind::Drawing(_), .. }]));
        let choice = if keep { MergeChoice::Local } else { MergeChoice::Remote };
        local.git_merge(&plan, &[choice], "", &auth).unwrap();
        let merged = local.load(&p.id).unwrap();
        assert_eq!(merged.plain_text(), "one\ntwo\nthree\nfour remote");
        if keep {
            let index = if moved { 0 } else { 4 };
            assert!(matches!(merged.blocks[index].kind, BlockKind::Drawing(_)));
            assert_eq!(fs::read(p.second.0.join(path)).unwrap(), b"new scene");
        } else {
            assert!(merged.asset_sources().is_empty());
            if remove_file { assert!(!p.second.0.join(path).exists()); }
            else { assert_eq!(fs::read(p.second.0.join(path)).unwrap(), b"original"); }
            let changes: Vec<_> = p.second.git().status().unwrap().changes.into_iter().map(|c| c.path).collect();
            assert!(changes.is_empty(), "moved={moved}, remove_file={remove_file}, changes={changes:?}");
        }
    }
}

#[test]
fn keeping_a_child_in_a_deleted_tree_exposes_the_remaining_trash_subtree() {
    let p = Pair::new();
    let mut remote = p.first.store();
    let child = remote.create_from_in(&doc("Child"), Some(&p.id)).unwrap();
    let grandchild = remote.create_from_in(&doc("Grandchild"), Some(&child)).unwrap();
    let leaf = remote.create_from_in(&doc("Leaf"), Some(&grandchild)).unwrap();
    p.publish();
    let auth = Auth::default();
    let mut local = p.second.store();
    local.git_pull(&auth).unwrap();
    remote.delete(&p.id).unwrap();
    local.rename(&child, "Kept").unwrap();
    let plan = p.plan();
    let choices: Vec<_> = plan.conflicts().iter().map(|c| if c.kind == MergeKind::Parent {
        MergeChoice::Parent(None)
    } else { MergeChoice::Local }).collect();
    local.git_merge(&plan, &choices, "keep child", &auth).unwrap();
    let roots = local.list_trash();
    assert_eq!(roots.len(), 2);
    assert!(roots.iter().any(|t| t.id == grandchild));
    assert_eq!(local.list_trash_in(Some(&grandchild))[0].id, leaf);
    local.restore(&grandchild).unwrap();
    assert_eq!(local.list().len(), 3);
    assert_eq!(local.list_trash()[0].id, p.id);
}
