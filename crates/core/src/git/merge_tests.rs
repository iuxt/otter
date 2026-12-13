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

    fn plan(&self) -> Arc<MergePlan> {
        let auth = Auth::default();
        self.first.git().commit("remote").unwrap().unwrap();
        self.first.git().push(&auth).unwrap();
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
