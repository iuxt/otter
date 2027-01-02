use super::*;
use crate::manifest::Manifest;

struct Library(PathBuf);
impl Library {
    fn new() -> Self { Self(std::env::temp_dir().join(format!("otter-virtual-test-{}", uuid::Uuid::new_v4()))) }
    fn open(&self) -> Store { Store::open_at(self.0.clone()).unwrap() }
    fn manifest(&self) -> Manifest { Manifest::parse(&std::fs::read(self.0.join("metadata.json")).unwrap()).unwrap() }
}
impl Drop for Library { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
fn doc(title: &str) -> Document { Document { title: crate::model::RichText::plain(title), ..Default::default() } }

#[test]
fn default_library_uses_nested_documents_and_fixed_body_files_without_git() {
    let lib = Library::new(); let mut s = lib.open();
    assert!(!s.git_enabled());
    let a = s.create_from_in(&doc("Projects"), None).unwrap(); let b = s.create_from_in(&doc("Nested"), Some(&a)).unwrap();
    let id = s.create_from_in(&doc("Title"), Some(&b)).unwrap();
    let second = s.create_from_in(&doc("Title"), Some(&b)).unwrap();
    let path = s.file_path(&id).unwrap(); let second_path = s.file_path(&second).unwrap();
    assert_eq!(path, lib.0.join(format!("Notes/{id}.xml")));
    assert_eq!(second_path, lib.0.join(format!("Notes/{second}.xml")));
    let bytes = std::fs::read(&path).unwrap(); let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
    let second_bytes = std::fs::read(&second_path).unwrap();
    s.set_parent(&a, Some(&b)).unwrap_err();
    s.set_parent(&b, None).unwrap(); s.set_parent(&id, Some(&a)).unwrap();
    s.rename(&a, "Renamed folder").unwrap(); s.rename(&id, "New title").unwrap(); s.rename(&second, "New child title").unwrap();
    assert!(!lib.0.join("metadata.json.bak").exists());
    assert_eq!(std::fs::read(&path).unwrap(), bytes); assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), stamp);
    assert_eq!(std::fs::read(&second_path).unwrap(), second_bytes); assert_eq!(s.file_path(&id).unwrap(), path);
    assert!(!lib.0.join("Projects").exists()); assert!(!lib.0.join("Renamed folder").exists());
    let manifest = lib.manifest();
    assert_eq!(manifest.version, crate::manifest::VERSION); assert_eq!(manifest.notes.len(), 4);
    let note = manifest.notes.iter().find(|n| n.id == id).unwrap(); assert_eq!(note.parent.as_deref(), Some(a.as_str())); assert_eq!(note.title, "New title");
    let mut reopened = lib.open(); assert_eq!(reopened.load(&id).unwrap().title.text, "New title");
    assert_eq!(reopened.list().iter().find(|e| e.id == second).unwrap().title, "New child title");
}

#[test]
fn an_oversized_manifest_update_leaves_the_library_readable() {
    let lib = Library::new(); let mut store = lib.open();
    let id = store.create_from(&doc("Original")).unwrap();
    let mut manifest = lib.manifest();
    let free = crate::manifest::MAX_BYTES - serde_json::to_vec_pretty(&manifest).unwrap().len() - 128;
    manifest.extra.insert("padding".into(), serde_json::Value::String("x".repeat(free)));
    let original = serde_json::to_vec_pretty(&manifest).unwrap();
    let path = lib.0.join(FILE);
    std::fs::write(&path, &original).unwrap();

    let error = store.rename(&id, &"a".repeat(1024)).unwrap_err();
    assert!(error.to_string().contains("清单超过大小限制"));
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(store.load(&id).unwrap().title.text, "Original");
    assert_eq!(lib.open().load(&id).unwrap().title.text, "Original");
    store.rename(&id, "Retry").unwrap();
    assert_eq!(lib.open().load(&id).unwrap().title.text, "Retry");
}

#[test]
fn restoring_an_oversized_manifest_preserves_body_and_edit_baselines() {
    let lib = Library::new(); let mut store = lib.open();
    let old = docxml::parse(&format!("<title>{}</title><p>old</p>", "a".repeat(1024))).unwrap();
    let id = store.create_from(&old).unwrap();
    assert!(store.save_version_now(&id).unwrap());
    let name = store.versions(&id)[0].name.clone();
    let current = docxml::parse("<title>T</title><p>current</p>").unwrap();
    store.save(&id, &current).unwrap();
    let baseline = store.edit_baseline(&id).unwrap();
    let mut manifest = lib.manifest();
    let free = crate::manifest::MAX_BYTES - serde_json::to_vec_pretty(&manifest).unwrap().len() - 128;
    manifest.extra.insert("padding".into(), serde_json::Value::String("x".repeat(free)));
    let original = serde_json::to_vec_pretty(&manifest).unwrap();
    std::fs::write(lib.0.join(FILE), &original).unwrap();

    assert!(store.restore_version(&id, &name).unwrap_err().to_string().contains("清单超过大小限制"));
    assert_eq!(std::fs::read(lib.0.join(FILE)).unwrap(), original);
    assert_eq!(std::fs::read(store.path(&id)).unwrap(), baseline.as_bytes());
    assert_eq!(store.edit_baseline(&id).unwrap(), baseline);
    assert_eq!(store.loaded_titles.borrow()[&id], "T");
    assert_eq!(store.load(&id).unwrap().title.text, "T");
    assert_eq!(lib.open().load(&id).unwrap().plain_text(), "current");
    store.save_for_edit(&id, &doc("Retry")).unwrap();
}

#[test]
fn restoring_rolls_back_the_body_if_the_manifest_rename_fails() {
    let lib = Library::new(); let mut store = lib.open();
    let id = store.create_from(&doc("Current")).unwrap();
    let baseline = store.edit_baseline(&id).unwrap();
    let _lock = store.begin_write().unwrap();
    let mut next = store.index[&id].clone();
    next.name = Some("Selected".into());
    // Simulate a destination that cannot be atomically replaced after the lock was taken.
    let path = lib.0.join(FILE);
    std::fs::rename(&path, lib.0.join("before.json")).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(store.restore_virtual_body(&id, next, &baseline, "<title>Selected</title>").is_err());
    assert_eq!(std::fs::read(store.path(&id)).unwrap(), baseline.as_bytes());
    assert_eq!(store.edit_baseline(&id).unwrap(), baseline);
    assert_eq!(store.loaded_titles.borrow()[&id], "Current");
    assert_eq!(store.load(&id).unwrap().title.text, "Current");
}

#[test]
fn confirmed_deletion_rechecks_all_branches_before_trashing_any_page() {
    let lib = Library::new(); let mut s = lib.open();
    let a = s.create_from(&doc("First")).unwrap();
    let b = s.create_from(&doc("Second")).unwrap();
    let child = s.create_from_in(&doc("Child"), Some(&b)).unwrap();
    let draft = s.create_from(&doc("Draft")).unwrap();
    let selected = vec![a.clone(), b.clone(), child.clone()];
    let plan = DeletePlan::new(selected.clone(), &s.list());
    assert!(plan.has_children() && !plan.contains(&draft));
    let mut worker = s.tree_writer();
    let mut peer = lib.open();
    peer.set_parent(&draft, Some(&child)).unwrap();
    let before = lib.manifest();
    let journal = worker.track_file_changes();
    assert!(worker.delete_confirmed(&plan).is_err());
    assert!(journal.take().is_empty());
    assert_eq!(lib.manifest(), before);

    let refreshed = DeletePlan::new(selected, &worker.list());
    assert!(refreshed.contains(&draft));
    peer.set_parent(&draft, None).unwrap();
    assert!(worker.delete_confirmed(&refreshed).is_err());
    assert!(lib.manifest().trash.is_empty());
    // A rename outside the selection doesn't invalidate it.
    peer.rename(&draft, "Still active").unwrap();
    let journal = worker.track_file_changes();
    worker.delete_confirmed(&plan).unwrap();
    assert_eq!(worker.trash[&child].root.as_ref(), Some(&b));
    assert_eq!(worker.list_trash().len(), 2);
    let changes = journal.take();
    assert_eq!(changes.len(), 3);
    worker.apply_file_history(&changes, false).unwrap();
    assert_eq!(worker.index[&child].parent.as_ref(), Some(&b));
    assert_eq!(worker.load(&draft).unwrap().title.text, "Still active");
}

#[test]
fn virtual_tree_delete_restore_and_undo_preserve_structure_and_bytes() {
    let lib = Library::new(); let mut s = lib.open();
    let root = s.create_from_in(&doc("Root"), None).unwrap(); let child = s.create_from_in(&doc("Child"), Some(&root)).unwrap();
    let id = s.create_from_in(&doc("Nested document"), Some(&child)).unwrap(); let path = s.file_path(&id).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let journal = s.track_file_changes(); s.delete(&root).unwrap(); let changes = journal.take();
    assert_eq!(changes.len(), 3); assert!(lib.manifest().notes.is_empty()); assert_eq!(lib.manifest().trash.len(), 3);
    assert!(path.is_file()); assert_eq!(s.list_trash().len(), 1);
    s.apply_file_history(&changes, false).unwrap(); assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(s.index[&id].parent.as_deref(), Some(child.as_str())); assert_eq!(s.index[&child].parent.as_deref(), Some(root.as_str()));
    s.apply_file_history(&changes, true).unwrap(); s.restore(&root).unwrap(); assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert!(!lib.0.join("metadata.json.bak").exists());
    s.delete(&root).unwrap(); assert_eq!(lib.manifest().trash.len(), 3);
    assert!(s.list().is_empty()); assert!(path.is_file());
    assert_eq!(std::fs::read(s.trash_path(&id)).unwrap(), bytes);
}

#[test]
fn trash_opens_parent_and_child_documents_and_history_without_writing_bodies() {
    let lib = Library::new(); let mut s = lib.open();
    let folder = s.create_from_in(&doc("Deleted folder"), None).unwrap(); let nested = s.create_from_in(&doc("Nested"), Some(&folder)).unwrap();
    let xml = s.create_from_in(&doc("Stored title"), Some(&nested)).unwrap();
    s.rename(&xml, "Manifest title").unwrap();
    std::fs::create_dir_all(lib.0.join(IMAGE)).unwrap();
    std::fs::write(lib.0.join(IMAGE).join("picture.png"), b"picture bytes").unwrap();
    let second = s.create_from_in(&crate::docxml::parse("<title>Image note</title><h1>Heading</h1><img path=\"Images/picture.png\"/>").unwrap(), Some(&nested)).unwrap();
    let ids = [&xml, &second];
    let bodies: Vec<_> = ids.iter().map(|id| (s.file_path(id).unwrap(), std::fs::read(s.file_path(id).unwrap()).unwrap())).collect();
    for id in ids { assert!(s.save_version_now(id).unwrap()); }
    s.delete(&folder).unwrap();
    let manifest = std::fs::read(lib.0.join("metadata.json")).unwrap();
    let mut reopened = lib.open();
    assert!(reopened.list().is_empty()); assert_eq!(reopened.list_trash()[0].id, folder);
    assert_eq!(reopened.list_trash_in(Some(&folder))[0].id, nested);
    assert_eq!(reopened.list_trash_in(Some(&nested)).len(), 2);
    assert_eq!(reopened.load_trash(&folder).unwrap().title.text, "Deleted folder");
    assert_eq!(reopened.load_trash(&xml).unwrap().title.text, "Manifest title");
    let image_note = reopened.load_trash(&second).unwrap();
    assert_eq!(image_note.title.text, "Image note"); assert!(image_note.plain_text().contains("Heading"));
    let assets = image_note.asset_sources();
    assert_eq!(assets.len(), 1);
    assert!(Path::new(&assets[0]).starts_with(Path::new(IMAGE).join(&second)));
    assert_eq!(std::fs::read(lib.0.join(&assets[0])).unwrap(), b"picture bytes");
    for id in [&xml, &second] {
        let versions = reopened.versions(id); assert_eq!(versions.len(), 1);
        let name = &versions[0].name;
        assert!(!reopened.version_document(id, name).unwrap().title.text.is_empty());
        assert!(reopened.version_diff(id, name, None).is_ok());
        reopened.set_version_label(id, name, Some("Before deletion")).unwrap();
        assert_eq!(reopened.versions(id)[0].label.as_deref(), Some("Before deletion"));
        assert!(reopened.save_version_now(id).is_err()); assert!(reopened.restore_version(id, name).is_err());
        assert!(reopened.save(id, &doc("Must not write")).is_err());
    }
    assert_eq!(std::fs::read(lib.0.join("metadata.json")).unwrap(), manifest);
    for (path, bytes) in bodies { assert_eq!(std::fs::read(path).unwrap(), bytes); }
    let name = reopened.versions(&second)[0].name.clone(); reopened.delete_version(&second, &name).unwrap();
    assert!(reopened.versions(&second).is_empty());
    reopened.restore(&folder).unwrap();
    assert_eq!(reopened.versions(&xml)[0].label.as_deref(), Some("Before deletion"));
    assert_eq!(reopened.load(&xml).unwrap().title.text, "Manifest title");
}

#[test]
fn metadata_is_authoritative_and_other_handles_reload_it() {
    let lib = Library::new(); let mut a = lib.open(); let mut b = lib.open();
    let id = a.create_from(&doc("Original")).unwrap(); let folder = b.create_from_in(&doc("Virtual"), None).unwrap();
    a.set_parent(&id, Some(&folder)).unwrap(); b.rename(&id, "Metadata title").unwrap();
    let previous_shape = Store::shape_at(&lib.0);
    a.rename(&folder, "Updated virtual").unwrap(); assert_ne!(Store::shape_at(&lib.0), previous_shape);
    assert_eq!(a.list().iter().find(|e| e.id == id).unwrap().title, "Metadata title");
    std::fs::remove_file(a.file_path(&id).unwrap()).unwrap();
    assert!(a.list().iter().any(|e| e.id == id)); assert!(lib.manifest().notes.iter().any(|n| n.id == id));
    assert!(a.load(&id).is_err());
}

#[test]
fn invalid_manifests_are_rejected_and_unknown_fields_survive_writes() {
    let lib = Library::new(); let mut s = lib.open(); let folder = s.create_from_in(&doc("Folder"), None).unwrap();
    let id = s.create_from_in(&doc("Note"), Some(&folder)).unwrap();
    let mut manifest = lib.manifest(); manifest.extra.insert("custom".into(), serde_json::json!({"keep": true}));
    manifest.notes.iter_mut().find(|n| n.id == id).unwrap().extra.insert("sourcePath".into(), "old/path.md".into());
    let path = lib.0.join("metadata.json");
    let backup = lib.0.join("metadata.json.bak");
    save_json(&path, &manifest).unwrap();
    let previous = std::fs::read(&path).unwrap(); std::fs::write(&backup, &previous).unwrap();
    s.rename(&id, "Edited").unwrap();
    assert_eq!(std::fs::read(&backup).unwrap(), previous);
    let valid = lib.manifest(); assert_eq!(valid.extra["custom"]["keep"], true); assert_eq!(valid.notes.iter().find(|n| n.id == id).unwrap().extra["sourcePath"], "old/path.md");
    let mut bad = valid.clone(); bad.notes[0].filename = "../outside.xml".into(); assert!(bad.validate().is_err());
    let mut bad = valid.clone(); bad.notes[0].filename = format!("{}.md", bad.notes[0].id); assert!(bad.validate().is_err());
    let mut bad = valid.clone(); bad.trash.push(crate::manifest::Deleted {
        id: id.clone(), title: String::new(), filename: format!("{id}.md"), parent: None,
        created: 0, modified: 0, deleted: 1, root: None, options: Default::default(), extra: Default::default(),
    });
    bad.notes.retain(|note| note.id != id); assert!(bad.validate().is_err());
    let mut bad = valid.clone(); bad.notes.iter_mut().find(|n| n.id == id).unwrap().parent = Some(id.clone()); assert!(bad.validate().is_err());
    let mut bad = valid.clone(); bad.notes.iter_mut().find(|n| n.id == folder).unwrap().parent = Some(id.clone()); assert!(bad.validate().is_err());
    let mut bad = valid; bad.notes.push(bad.notes[0].clone()); assert!(bad.validate().is_err());
    let body_path = s.path(&id); let body = std::fs::read(&body_path).unwrap();
    std::fs::write(&path, b"broken JSON").unwrap();
    assert!(s.delete(&id).is_err()); assert!(Store::open_at(lib.0.clone()).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"broken JSON");
    assert_eq!(std::fs::read(&backup).unwrap(), previous);
    assert_eq!(std::fs::read(&body_path).unwrap(), body);
}

#[test]
fn unknown_options_survive_renaming_another_note_trash_and_restore() {
    let lib = Library::new(); let mut s = lib.open();
    let a = s.create_from(&doc("A")).unwrap();
    let b = s.create_from(&doc("B")).unwrap();
    let path = lib.0.join(FILE);
    let mut data: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let custom = serde_json::json!({"keep": [true, 42, null]});
    let note = data["notes"].as_array_mut().unwrap().iter_mut().find(|n| n["id"] == a).unwrap();
    note["options"]["custom"] = custom.clone();
    std::fs::write(&path, serde_json::to_vec_pretty(&data).unwrap()).unwrap();
    s.rename(&b, "Changed").unwrap();
    let manifest = lib.manifest();
    assert_eq!(manifest.notes.iter().find(|n| n.id == a).unwrap().options.extra["custom"], custom);
    assert!(manifest.notes.iter().find(|n| n.id == b).unwrap().options.extra.is_empty());
    s.set_pinned(&a, true).unwrap();
    s.delete(&a).unwrap();
    assert_eq!(lib.manifest().trash[0].options.extra["custom"], custom);
    let mut reopened = lib.open();
    reopened.restore(&a).unwrap();
    let manifest = lib.manifest();
    let options = &manifest.notes.iter().find(|n| n.id == a).unwrap().options;
    assert_eq!(options.extra["custom"], custom);
    assert!(options.pinned);
}

#[test]
fn save_rechecks_manifest_after_same_size_external_change() {
    let lib = Library::new(); let mut store = lib.open();
    let id = store.create_from(&doc("Note")).unwrap();
    let file = lib.0.join(FILE);
    let body = store.path(&id);
    let original = std::fs::read(&body).unwrap();
    let json = std::fs::read_to_string(&file).unwrap();
    let version = crate::manifest::VERSION.to_string();
    let invalid = json.replacen(&format!("\"version\": {version}"), &format!("\"version\": {}", "0".repeat(version.len())), 1);
    assert_ne!(json, invalid);
    assert_eq!(json.len(), invalid.len());
    std::fs::write(&file, invalid).unwrap();
    assert!(store.save(&id, &doc("Changed")).is_err());
    assert_eq!(std::fs::read(&body).unwrap(), original);
}

#[test]
fn virtual_assets_stay_relative_and_git_moves_only_change_manifest() {
    use crate::{model::{Block, BlockKind, RichText}, git::{LibraryRepo, Config}};
    let lib = Library::new(); let mut s = lib.open();
    let shape = Store::shape_at(&lib.0);
    std::fs::create_dir_all(lib.0.join("Images")).unwrap(); std::fs::write(lib.0.join("Images/test.png"), b"picture").unwrap();
    std::fs::create_dir_all(lib.0.join("Files")).unwrap();
    std::fs::write(lib.0.join("Files/attachment.md"), b"attachment").unwrap();
    assert_eq!(Store::shape_at(&lib.0), shape);
    let mut document = doc("Images"); document.blocks = vec![Block::new(BlockKind::Image { src_kind: "path".into(), src: "Images/test.png".into(), width: None, height: None, caption: None, crop: None }, RichText::default())];
    let id = s.create_from(&document).unwrap(); let path = s.file_path(&id).unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().contains(&format!("Images/{id}/")));
    let sources = s.load(&id).unwrap().asset_sources();
    assert!(Path::new(&sources[0]).starts_with(Path::new("Images").join(&id)));
    assert_eq!(std::fs::read(lib.0.join(&sources[0])).unwrap(), b"picture");
    let loaded = s.load_for_edit(&id, false).unwrap(); s.save(&id, &loaded).unwrap();
    assert!(!std::fs::read_to_string(&path).unwrap().contains(lib.0.to_str().unwrap()));
    let folder = s.create_from_in(&doc("Virtual"), None).unwrap(); s.enable_git().unwrap();
    let repo = LibraryRepo::open(&lib.0).unwrap(); repo.configure(&Config { name: "Test".into(), email: "test@example.invalid".into(), ..Default::default() }).unwrap();
    repo.commit("initial").unwrap(); let bytes = std::fs::read(&path).unwrap();
    s.set_parent(&id, Some(&folder)).unwrap(); s.rename(&folder, "Changed").unwrap(); s.rename(&id, "New title").unwrap();
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    let changes = repo.status().unwrap().changes; assert_eq!(changes.len(), 1); assert_eq!(changes[0].path, "metadata.json");
    repo.commit("metadata").unwrap(); assert_eq!(s.git_versions(&id).unwrap().len(), 2);
}

#[test]
fn pasting_an_image_copies_original_bytes_into_the_destination_note() {
    use crate::model::{Block, BlockKind, RichText, Table, TableCell};
    let lib = Library::new(); let mut store = lib.open();
    let a = store.create_from(&doc("A")).unwrap();
    let b = store.create_from(&doc("B")).unwrap();
    let src = write_image(&lib.0, &a, "original.png", b"original image").unwrap();
    let image = Block::new(BlockKind::Image { src_kind: "path".into(), src: src.clone(), width: Some(120.), height: None,
        caption: Some("Caption".into()), crop: Some([0.1, 0.1, 0.9, 0.9]) }, RichText::default());
    let mut cell = TableCell::empty();
    cell.blocks = vec![image];
    let mut original = doc("A");
    original.blocks = vec![Block::new(BlockKind::Table(Table { col_widths: vec![120.], header_rows: 0, header_col: false, rows: vec![vec![cell]] }), RichText::default())];
    store.save(&a, &original).unwrap();
    let mut pasted = docxml::parse(&docxml::serialize(&original)).unwrap().blocks;
    Store::copy_pasted_assets(&lib.0, &a, &mut pasted).unwrap();
    assert_eq!(std::fs::read_dir(lib.0.join("Images").join(&a)).unwrap().count(), 1);
    Store::copy_pasted_assets(&lib.0, &b, &mut pasted).unwrap();
    let mut target = doc("B");
    target.blocks = vec![Block::text("")];
    let mut editor = crate::editor::core::Core::new(target);
    editor.paste_blocks(pasted);
    let destination = editor.doc;
    let copied = destination.asset_sources().pop().unwrap();
    assert!(copied.starts_with(&format!("Images/{b}/")));
    assert_eq!(std::fs::read(lib.0.join(&copied)).unwrap(), b"original image");
    store.save(&b, &destination).unwrap();
    assert_eq!(store.load(&a).unwrap().asset_sources(), [src.as_str()]);
    let mut pasted_again = docxml::parse(&docxml::serialize(&original)).unwrap().blocks;
    Store::copy_pasted_assets(&lib.0, &b, &mut pasted_again).unwrap();
    assert_eq!(std::fs::read_dir(lib.0.join("Images").join(&b)).unwrap().count(), 1);
    std::fs::write(lib.0.join(src), b"changed original").unwrap();
    let loaded = store.load(&b).unwrap();
    assert_eq!(loaded.asset_sources(), [copied.as_str()]);
    loaded.for_each_block(|block| {
        if let BlockKind::Image { width, caption, crop, .. } = &block.kind {
            assert_eq!((*width, caption.as_deref(), *crop), (Some(120.), Some("Caption"), Some([0.1, 0.1, 0.9, 0.9])));
        }
    });
    assert_eq!(std::fs::read(lib.0.join(copied)).unwrap(), b"original image");
}

#[test]
fn copies_and_imports_keep_inline_files_drawings_and_previews_with_their_note() {
    let lib = Library::new(); let mut store = lib.open();
    let source = store.create_from(&doc("Source")).unwrap();
    let target = store.create_from(&doc("Target")).unwrap();
    let file = format!("Files/{source}/Report.pdf");
    std::fs::create_dir_all(lib.0.join("Files").join(&source)).unwrap();
    std::fs::write(lib.0.join(&file), b"attachment").unwrap();
    let preview = write_image(&lib.0, &source, "preview.png", b"preview").unwrap();
    let drawing = Store::save_drawing(&lib.0, &source, b"scene", 400, 200).unwrap();
    let xml = format!(r#"<title>Source</title><p><source path="{file}" name="Inline report"/></p><figure><source path="{file}" name="Report"/></figure><drawing path="{}" preview="{preview}" width="400" height="200"/>"#, drawing.source);
    let original = docxml::parse(&xml).unwrap();
    store.save(&source, &original).unwrap();

    let mut copied = docxml::parse(&xml).unwrap();
    copied.title = crate::model::RichText::plain("Target");
    let before_paste = copied.asset_sources();
    Store::copy_pasted_assets(&lib.0, &target, &mut copied.blocks).unwrap();
    let owned = copied.asset_sources();
    assert_eq!(owned.len(), 4);
    for (src, dest) in before_paste.iter().zip(&owned) {
        let dir = src.split('/').next().unwrap();
        assert!(dest.starts_with(&format!("{dir}/{target}/")), "{dest}");
        assert_eq!(std::fs::read(lib.0.join(src)).unwrap(), std::fs::read(lib.0.join(dest)).unwrap());
    }
    assert_eq!(owned[0], owned[1]);
    store.save(&target, &copied).unwrap();
    let duplicate = store.create_from(&copied).unwrap();
    for asset in store.load(&duplicate).unwrap().asset_sources() {
        assert_eq!(asset.split('/').nth(1), Some(duplicate.as_str()));
    }
    Store::update_drawing(&lib.0, &source, &drawing.source, &crate::git::Pointer::of(b"scene"), b"edited source", 600, 400).unwrap();
    assert_eq!(std::fs::read(lib.0.join(&owned[2])).unwrap(), b"scene");
    assert_eq!(store.load(&target).unwrap().asset_sources(), owned);

    // Dropping a raw body into Notes uses the same ownership enforcement.
    std::fs::write(lib.0.join("Notes/adopt.xml"), xml).unwrap();
    store.list();
    let adopted = store.manifest.notes.iter().find(|note| note.title == "Source" && note.id != source).unwrap();
    for asset in store.load(&adopted.id).unwrap().asset_sources() {
        assert_eq!(asset.split('/').nth(1), Some(adopted.id.as_str()));
    }
}

#[test]
fn markdown_attachment_links_get_owned_paths_and_keep_their_labels() {
    let lib = Library::new(); let mut store = lib.open();
    let source = store.create_from(&doc("Source")).unwrap();
    let target = store.create_from(&doc("Target")).unwrap();
    let path = format!("Files/{source}/My report.pdf");
    std::fs::create_dir_all(lib.0.join("Files").join(&source)).unwrap();
    std::fs::write(lib.0.join(&path), b"report").unwrap();
    let clipboard = format!("[**Report**](../%46iles/{source}/My%20report.pdf#page=2)");
    let mut copied = crate::markdown::parse_file(&clipboard, "Target", None);
    Store::copy_pasted_assets(&lib.0, &target, &mut copied.blocks).unwrap();
    store.save(&target, &copied).unwrap();
    let text = std::fs::read_to_string(store.file_path(&target).unwrap()).unwrap();
    assert!(text.contains(&format!("href=\"Files/{target}/")), "{text}");
    assert!(text.contains("My%20report.pdf#page=2\""), "{text}");
    let saved = store.load(&target).unwrap();
    let assets = saved.asset_sources();
    let link = assets[0].split('#').next().unwrap();
    let path = relative_asset_path(&crate::markdown::percent_decode(link)).unwrap();
    assert_eq!(std::fs::read(lib.0.join(path)).unwrap(), b"report");
}

#[test]
fn drawing_updates_require_an_active_owner_and_a_current_reference() {
    use crate::git::Pointer;
    let lib = Library::new(); let mut s = lib.open();
    let id = s.create_from(&doc("A")).unwrap();
    let drawing = Store::insert_drawing_for_edit(&lib.0, &id, b"new", 300, 200).unwrap();
    let path = &drawing.source;
    // A second edit can arrive before the first body autosave.
    let baseline = s.edit_baseline(&id).unwrap();
    assert!(Store::update_drawing(&lib.0, &id, path, &Pointer::of(b"new"), b"orphan", 300, 200).is_err());
    Store::update_drawing_for_edit(&lib.0, &id, path, &Pointer::of(b"new"), b"saved", (300, 200), Some(&baseline)).unwrap();
    let note = docxml::parse(&format!(r#"<title>A</title><drawing path="{path}" width="300" height="200"/>"#)).unwrap();
    s.save(&id, &note).unwrap();
    let baseline = s.edit_baseline(&id).unwrap();
    let stale = || Store::update_drawing_for_edit(&lib.0, &id, path, &Pointer::of(b"saved"), b"stale", (300, 200), Some(&baseline));
    let mut peer = lib.open();
    peer.delete(&id).unwrap();
    assert!(stale().is_err());
    assert!(Store::insert_drawing_for_edit(&lib.0, &id, b"trashed", 300, 200).is_err());
    assert_eq!(std::fs::read_dir(lib.0.join(DRAWING).join(&id)).unwrap().count(), 1);
    assert!(Store::update_drawing(&lib.0, &id, path, &Pointer::of(b"saved"), b"trashed", 300, 200).is_err());
    assert_eq!(std::fs::read(lib.0.join(path)).unwrap(), b"saved");
    peer.restore(&id).unwrap();
    peer.save(&id, &doc("A")).unwrap();
    assert!(stale().is_err());
    assert!(Store::update_drawing(&lib.0, &id, path, &Pointer::of(b"saved"), b"removed", 300, 200).is_err());
    assert_eq!(std::fs::read(lib.0.join(path)).unwrap(), b"saved");
}

#[test]
fn editing_a_legacy_drawing_copies_before_updating() {
    let lib = Library::new(); let mut store = lib.open();
    let a = store.create_from(&doc("A")).unwrap();
    let b = store.create_from(&doc("B")).unwrap();
    let original = Store::save_drawing(&lib.0, &a, b"original", 300, 200).unwrap();
    let updated = Store::update_drawing(&lib.0, &b, &original.source, &crate::git::Pointer::of(b"original"), b"updated", 300, 200).unwrap();
    assert!(updated.source.starts_with(&format!("Drawings/{b}/")));
    assert_eq!(std::fs::read(lib.0.join(updated.source)).unwrap(), b"updated");
    assert_eq!(std::fs::read(lib.0.join(original.source)).unwrap(), b"original");
}

#[test]
fn metadata_title_conflicts_do_not_overwrite_another_instances_rename() {
    let lib = Library::new(); let mut a = lib.open();
    let id = a.create_from(&doc("Old")).unwrap();
    let loaded = a.load_for_edit(&id, false).unwrap(); let mut b = lib.open(); b.rename(&id, "Other title").unwrap();
    assert!(a.save(&id, &loaded).unwrap_err().to_string().contains("标题"));
    assert_eq!(lib.open().load(&id).unwrap().title.text, "Other title");
    let fresh = a.load_for_edit(&id, false).unwrap(); a.save(&id, &fresh).unwrap();
    a.rename(&id, "Same app").unwrap(); a.accept_file_title(&id, "Same app").unwrap();
    a.save(&id, &doc("Same app")).unwrap();
}

#[test]
fn batch_creation_deletion_and_folder_move_undo_keep_virtual_paths() {
    let lib = Library::new(); let mut s = lib.open();
    let (a, b, id) = s.batch(|s| {
        let a = s.create_from_in(&doc("A"), None).unwrap(); let b = s.create_from_in(&doc("B"), Some(&a)).unwrap();
        let id = s.create_from_in(&doc("Nested"), Some(&b)).unwrap();
        let removed = s.create_from(&doc("Remove in batch")).unwrap(); s.delete(&removed).unwrap();
        (a, b, id)
    }).unwrap();
    assert_eq!(lib.manifest().notes.len(), 3); assert_eq!(lib.manifest().trash.len(), 1);
    let path = s.file_path(&id).unwrap(); let bytes = std::fs::read(&path).unwrap();
    let journal = s.track_file_changes(); s.set_parent(&b, None).unwrap(); let changes = journal.take();
    s.apply_file_history(&changes, false).unwrap(); assert_eq!(s.index[&b].parent.as_deref(), Some(a.as_str()));
    s.apply_file_history(&changes, true).unwrap(); assert!(s.index[&b].parent.is_none());
    assert_eq!(s.file_path(&id).unwrap(), path); assert_eq!(std::fs::read(path).unwrap(), bytes);
    assert_eq!(lib.open().list().len(), 3);
}

#[test]
fn deeply_nested_virtual_folders_restore_in_parent_order() {
    let lib = Library::new(); let mut s = lib.open();
    let chain = s.batch(|s| {
        let mut chain = vec![];
        for i in 0..70 { chain.push(s.create_from_in(&doc(&format!("Level {i}")), chain.last().map(String::as_str)).unwrap()); }
        chain
    }).unwrap();
    s.delete(&chain[0]).unwrap(); s.restore(&chain[0]).unwrap();
    for pair in chain.windows(2) { assert_eq!(s.index[&pair[1]].parent.as_deref(), Some(pair[0].as_str())); }
    assert_eq!(lib.manifest().notes.len(), 70);
}

#[test]
fn virtual_library_reuses_its_body_cache() {
    let lib = Library::new(); let mut s = lib.open(); let id = s.create_from(&doc("Cached note")).unwrap(); s.list();
    let mut reopened = lib.open(); assert!(reopened.parsed.contains_key(&id));
    assert_eq!(reopened.list()[0].title, "Cached note");
}

#[test]
fn trash_keeps_bodies_metadata_and_history_until_restored() {
    let lib = Library::new(); let mut s = lib.open();
    let root = s.create_from_in(&doc("Root"), None).unwrap(); let child = s.create_from_in(&doc("Child"), Some(&root)).unwrap();
    let xml = s.create_from_in(&doc("XML"), Some(&child)).unwrap();
    let second = s.create_from_in(&crate::markdown::parse_file("Keep **everything**.\n", "Second child", None), Some(&child)).unwrap();
    s.save_version_now(&xml).unwrap();
    let bodies: Vec<_> = [&xml, &second].into_iter().map(|id| (id.clone(), s.file_path(id).unwrap(), std::fs::read(s.file_path(id).unwrap()).unwrap())).collect();
    s.delete(&root).unwrap();
    let mut manifest = lib.manifest(); for t in &mut manifest.trash { t.deleted = 1; }
    save_json(&lib.0.join("metadata.json"), &manifest).unwrap();
    let metadata = std::fs::read(lib.0.join("metadata.json")).unwrap();
    let mut s = lib.open();
    for _ in 0..2 {
        let trash = s.list_trash(); assert_eq!(trash.len(), 1); assert_eq!(trash[0].id, root); assert_eq!(trash[0].deleted, 1);
        assert!(s.list().is_empty()); assert_eq!(std::fs::read(lib.0.join("metadata.json")).unwrap(), metadata);
        for (id, path, bytes) in &bodies { assert!(path.is_file()); assert_eq!(std::fs::read(s.trash_path(id)).unwrap(), *bytes); }
    }
    assert_eq!(crate::versions::list(&s.history_base(), &xml, true).len(), 1);
    assert!(!s.restore(&root).unwrap()); assert!(s.list_trash().is_empty());
    for (id, path, bytes) in bodies { assert_eq!(std::fs::read(path).unwrap(), bytes); assert_eq!(s.index[&id].parent.as_deref(), Some(child.as_str())); }
    assert_eq!(s.index[&child].parent.as_deref(), Some(root.as_str())); assert_eq!(s.versions(&xml).len(), 1);
}

#[test]
fn permanently_delete_removes_owned_files_and_preserves_git_history() {
    use crate::git::{Config, LibraryRepo};
    let lib = Library::new(); let mut store = lib.open();
    let parent = store.create_from(&doc("Parent")).unwrap();
    let child = store.create_from_in(&doc("Child"), Some(&parent)).unwrap();
    let separate = store.create_from_in(&doc("Previously trashed"), Some(&parent)).unwrap();
    let live = store.create_from(&doc("Live")).unwrap();
    let mut peer = lib.open();
    assert!(peer.permanently_delete(&live).is_err());
    for id in [&parent, &child, &separate, &live] {
        assert!(store.save_version_now(id).unwrap());
        for dir in RESOURCE_DIRS {
            let owned = lib.0.join(dir).join(id);
            std::fs::create_dir_all(&owned).unwrap();
            std::fs::write(owned.join("original.txt"), format!("{dir}/{id}")).unwrap();
        }
    }
    store.delete(&separate).unwrap(); store.delete(&parent).unwrap();
    // Include a snapshot still in its original directory after a partial move.
    let history = store.history_base().join("history").join(&child);
    std::fs::create_dir_all(history.parent().unwrap()).unwrap();
    std::fs::rename(store.history_base().join("history-trash").join(&child), &history).unwrap();
    store.enable_git().unwrap();
    let repo = LibraryRepo::open(&lib.0).unwrap();
    repo.configure(&Config { name: "Test".into(), email: "test@example.invalid".into(), ..Default::default() }).unwrap();
    let commit = store.git_commit("Before deletion").unwrap().unwrap();
    let paths = [&parent, &child].map(|id| store.trash_path(id));
    let version = store.versions(&parent).remove(0);

    assert_eq!(peer.permanently_delete(&parent).unwrap(), [parent.clone(), child.clone()]);
    assert!(store.set_version_label(&parent, &version.name, Some("Stale label")).is_err());
    assert!(store.save_version_now(&parent).is_err());
    assert!(paths.iter().all(|path| !path.exists()));
    for id in [&parent, &child] {
        for dir in RESOURCE_DIRS.into_iter().chain([".otter/history", ".otter/history-trash"]) {
            assert!(!lib.0.join(dir).join(id).exists());
        }
    }
    assert!(!lib.0.join(".otter/purge").exists());
    let mut reopened = lib.open();
    assert_eq!(reopened.list()[0].id, live);
    assert_eq!(reopened.list_trash()[0].id, separate);
    assert!(reopened.restore(&parent).is_err());
    assert!(reopened.load_trash(&separate).is_ok());
    assert_eq!(reopened.versions(&separate).len(), 1);
    for id in [&separate, &live] {
        for dir in RESOURCE_DIRS { assert!(lib.0.join(dir).join(id).join("original.txt").is_file()); }
    }
    assert!(reopened.git_commit("Permanently delete branch").unwrap().is_some());
    assert!(repo.revision(&commit, &parent).is_ok());
    let asset = format!("Images/{parent}/original.txt");
    let previous = repo.revision_asset(&commit, &asset).unwrap().unwrap();
    assert_eq!(std::fs::read_to_string(lib.0.join(previous)).unwrap(), format!("Images/{parent}"));
}

#[test]
fn trash_changes_only_metadata_and_never_readopts_bodies() {
    let lib = Library::new(); let mut a = lib.open(); let mut b = lib.open();
    let id = a.create_from(&doc("XML")).unwrap();
    let path = a.file_path(&id).unwrap(); let bytes = std::fs::read(&path).unwrap();
    let metadata = std::fs::metadata(&path).unwrap();
    let check_body = || {
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), metadata.modified().unwrap());
        #[cfg(unix)] { use std::os::unix::fs::MetadataExt; assert_eq!(std::fs::metadata(&path).unwrap().ino(), metadata.ino()); }
    };
    a.delete(&id).unwrap(); check_body();
    let manifest = lib.manifest(); assert!(manifest.notes.is_empty());
    assert_eq!(manifest.trash[0].body_rel(), format!("Notes/{id}.xml"));
    assert!(!lib.0.join(".otter/trash").exists());
    assert!(a.list().is_empty()); assert!(b.list().is_empty()); assert_eq!(b.list_trash()[0].id, id);
    let mut reopened = lib.open(); assert!(reopened.list().is_empty()); assert_eq!(reopened.list_trash()[0].id, id); check_body();
    reopened.restore(&id).unwrap(); check_body();
    assert!(a.list_trash().is_empty()); assert_eq!(b.list()[0].id, id);
}



#[test]
fn invalid_manifest_versions_are_refused_without_changing_the_library() {
    let lib = Library::new(); let mut store = lib.open();
    let id = store.create_from(&doc("Original")).unwrap();
    let body = std::fs::read(store.path(&id)).unwrap();
    let path = lib.0.join(FILE);
    let mut manifest = lib.manifest();
    for version in (0..crate::manifest::VERSION).chain([crate::manifest::VERSION + 1]) {
        manifest.version = version;
        let bytes = serde_json::to_vec(&manifest).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        let error = Store::open_library_at(lib.0.clone()).err().unwrap();
        assert!(format!("{error:#}").contains(&format!("不支持的文档库清单版本（当前为 {version}，需要 {}）", crate::manifest::VERSION)));
        assert!(store.save(&id, &doc("Changed")).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(std::fs::read(store.path(&id)).unwrap(), body);
        assert!(!lib.0.join(".git").exists());
    }

    std::fs::remove_file(&path).unwrap();
    assert!(Store::open_at(lib.0.clone()).is_err());
    assert!(!path.exists());
    assert_eq!(std::fs::read(store.path(&id)).unwrap(), body);
}

#[test]
fn restoring_a_deleted_branch_keeps_independent_deletions_in_trash() {
    let lib = Library::new(); let mut s = lib.open();
    let root = s.create_from(&doc("Parent")).unwrap();
    let branch = s.create_from_in(&doc("Branch"), Some(&root)).unwrap();
    let leaf = s.create_from_in(&doc("Leaf"), Some(&branch)).unwrap();
    let separate = s.create_from_in(&doc("Deleted earlier"), Some(&branch)).unwrap();
    s.delete(&separate).unwrap();
    s.delete(&root).unwrap();
    let before = std::fs::read(lib.0.join(FILE)).unwrap();
    let path = s.trash_path(&leaf);
    let body = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(s.restore(&branch).is_err());
    assert_eq!(std::fs::read(lib.0.join(FILE)).unwrap(), before);
    assert!(s.list().is_empty());
    std::fs::write(path, body).unwrap();
    assert!(s.restore(&branch).unwrap());
    assert!(s.index[&branch].parent.is_none());
    assert_eq!(s.index[&leaf].parent.as_deref(), Some(branch.as_str()));
    assert_eq!(s.list_trash().len(), 2);
    s.restore(&root).unwrap();
    assert_eq!(s.list_trash()[0].id, separate);
}

#[test]
fn upgrade_v5_requires_confirmation_and_only_changes_the_version_byte() {
    let lib = Library::new(); let mut store = lib.open();
    let parent = store.create_from(&doc("Parent")).unwrap();
    let child = store.create_from_in(&doc("Child"), Some(&parent)).unwrap();
    let deleted = store.create_from(&doc("Trash")).unwrap();
    store.delete(&deleted).unwrap();
    let body = store.path(&child);
    let original = std::fs::read(&body).unwrap();
    let timestamp = body.metadata().unwrap().modified().unwrap();
    let path = lib.0.join(FILE);
    let old = lib.0.join("quiet.json");
    let v6 = std::fs::read_to_string(&path).unwrap().replacen('{', "{\r\n  \"unknown\": {\"version\": 5},", 1);
    let v5 = v6.replacen("\"version\": 6", "\"version\": 5", 1);
    std::fs::write(&old, &v5).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(Store::is_library(&lib.0) && ManifestUpgrade::detect(&lib.0).unwrap() == Some(ManifestUpgrade::QuietV5));
    assert!(Store::open_at(lib.0.clone()).is_err());
    assert!(!path.exists() && store.rename(&parent, "No").is_err());
    assert_eq!(std::fs::read_to_string(&old).unwrap(), v5);
    ManifestUpgrade::QuietV5.apply(&lib.0).unwrap();
    assert!(!old.exists() && ManifestUpgrade::detect(&lib.0).ok().flatten().is_none());
    assert_eq!(std::fs::read_to_string(lib.0.join(".otter/quiet.json.bak")).unwrap(), v5);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), v6);
    assert!(ManifestUpgrade::QuietV5.apply(&lib.0).is_err());
    let mut reopened = lib.open();
    assert_eq!(reopened.index[&child].parent.as_deref(), Some(parent.as_str()));
    assert_eq!(reopened.load_trash(&deleted).unwrap().title.text, "Trash");
    assert_eq!(std::fs::read(&body).unwrap(), original);
    assert_eq!(body.metadata().unwrap().modified().unwrap(), timestamp);
    reopened.rename(&child, "After").unwrap();
    assert_eq!(lib.manifest().extra["unknown"]["version"], 5);
}

#[test]
fn upgrade_v5_rejects_invalid_sources_and_never_overwrites_existing_files() {
    let lib = Library::new(); std::fs::create_dir_all(lib.0.join(".otter")).unwrap();
    let old = lib.0.join("quiet.json"); let target = lib.0.join(FILE);
    for invalid in ["{", r#"{"version":4,"notes":[]}"#, r#"{"version":6,"notes":[]}"#,
        r#"{"version":5,"notes":[],"folders":[]}"#, r#"{"version":5,"version":5,"notes":[]}"#] {
        std::fs::write(&old, invalid).unwrap();
        assert!(ManifestUpgrade::detect(&lib.0).ok().flatten().is_none());
        assert!(ManifestUpgrade::QuietV5.apply(&lib.0).is_err());
        assert!(Store::open_at(lib.0.clone()).is_err());
        assert!(!target.exists());
        assert_eq!(std::fs::read_to_string(&old).unwrap(), invalid);
    }
    let valid = r#"{"notes":[],"version":5}"#;
    std::fs::write(&old, valid).unwrap();
    for path in [target, lib.0.join(".otter/quiet.json.bak")] {
        std::fs::write(&path, "do not overwrite").unwrap();
        assert!(ManifestUpgrade::QuietV5.apply(&lib.0).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "do not overwrite");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), valid);
        std::fs::remove_file(path).unwrap();
    }
    #[cfg(unix)] {
        let other = lib.0.join("other");
        std::fs::rename(&old, &other).unwrap();
        std::os::unix::fs::symlink(&other, &old).unwrap();
        assert!(ManifestUpgrade::detect(&lib.0).ok().flatten().is_none());
        assert!(ManifestUpgrade::QuietV5.apply(&lib.0).is_err());
        assert!(!lib.0.join(FILE).exists());
    }
}

#[test]
fn upgrade_otter_v6_preserves_bytes_and_rechecks_the_confirmed_filename() {
    let lib = Library::new();
    let mut store = lib.open();
    let id = store.create_from(&doc("Existing")).unwrap();
    let path = lib.0.join(FILE);
    let original = std::fs::read(&path).unwrap();
    let previous = lib.0.join("otter.json");
    std::fs::rename(&path, &previous).unwrap();
    let upgrade = ManifestUpgrade::detect(&lib.0).unwrap().unwrap();
    assert_eq!(upgrade, ManifestUpgrade::OtterV6);
    assert!(Store::is_library(&lib.0));
    let other = lib.0.join("quiet.json");
    std::fs::write(&other, r#"{"version":5,"notes":[]}"#).unwrap();
    assert!(ManifestUpgrade::detect(&lib.0).is_err());
    assert!(upgrade.apply(&lib.0).is_err());
    assert!(!path.exists());
    std::fs::remove_file(other).unwrap();
    upgrade.apply(&lib.0).unwrap();
    assert!(!previous.exists());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(std::fs::read(lib.0.join(".otter/otter.json.bak")).unwrap(), original);
    assert_eq!(lib.open().load(&id).unwrap().title.text, "Existing");
}

#[test]
fn background_rename_history_updates_only_our_title_baseline() {
    let lib = Library::new(); let mut s = lib.open();
    let id = s.create_from(&doc("cat")).unwrap();
    s.load_for_edit(&id, false).unwrap();
    let journal = s.track_file_changes();
    s.rename(&id, "dog").unwrap();
    let changes = journal.take();
    for redo in [false, true, false] {
        let mut writer = s.tree_writer();
        writer.apply_file_history(&changes, redo).unwrap();
        let entry = writer.list().remove(0);
        if redo { s.receive_tree(writer); }
        s.accept_file_title(&id, &entry.title).unwrap();
        assert_eq!(s.loaded_titles.borrow()[&id], if redo { "dog" } else { "cat" });
    }
    s.save(&id, &doc("catTEST")).unwrap();
    lib.open().rename(&id, "external").unwrap();
    assert!(s.save(&id, &doc("stale")).is_err());
    assert_eq!(lib.open().load(&id).unwrap().title.text, "external");
}

#[test]
fn manual_version_uses_manifest_title_without_rewriting_body() {
    let lib = Library::new(); let mut s = lib.open();
    let id = s.create_from(&doc("cat")).unwrap();
    let bytes = std::fs::read(s.path(&id)).unwrap();
    assert!(s.save_version_now(&id).unwrap());
    s.rename(&id, "dog").unwrap();
    assert!(s.save_version_now(&id).unwrap());
    assert!(!s.save_version_now(&id).unwrap());
    assert_eq!(std::fs::read(s.path(&id)).unwrap(), bytes);
    let versions = s.versions(&id);
    assert_eq!(versions.len(), 2);
    let name = &versions[0].name;
    assert_eq!(s.version_document(&id, name).unwrap().title.text, "dog");
    s.restore_version(&id, name).unwrap();
    assert_eq!(s.load(&id).unwrap().title.text, "dog");
    assert_eq!(s.versions(&id).len(), 2);

    let other = s.create_from(&doc("first")).unwrap();
    s.rename(&other, "second").unwrap();
    s.save(&other, &doc("third")).unwrap();
    assert_eq!(s.version_document(&other, &s.versions(&other)[0].name).unwrap().title.text, "second");
}

#[test]
fn undo_partial_restore_returns_subtree_to_original_trash_group() {
    let lib = Library::new(); let mut s = lib.open();
    let a = s.create_from(&doc("A")).unwrap();
    let b = s.create_from_in(&doc("B"), Some(&a)).unwrap();
    let c = s.create_from_in(&doc("C"), Some(&b)).unwrap();
    s.delete(&a).unwrap();
    let original = lib.manifest();
    let journal = s.track_file_changes();
    assert!(s.restore(&b).unwrap());
    let changes = journal.take();
    s.apply_file_history(&changes, false).unwrap();
    assert_eq!(lib.manifest(), original);
    s.apply_file_history(&changes, true).unwrap();
    assert_eq!(s.list().len(), 2);
    s.apply_file_history(&changes, false).unwrap();
    assert_eq!(s.list_trash().len(), 1);
    assert_eq!(s.list_trash_in(Some(&a))[0].id, b);
    assert_eq!(s.list_trash_in(Some(&b))[0].id, c);
    s.restore(&a).unwrap();
    assert_eq!(s.list().len(), 3);
    assert!(s.list_trash().is_empty());
}

#[test]
fn invalid_untracked_note_does_not_block_adoption() {
    let lib = Library::new(); let mut s = lib.open();
    let notes = lib.0.join("Notes");
    for name in ["a.xml", "b.xml", "c.xml"] {
        std::fs::write(notes.join(name), "<title>ok</title><p>body</p>").unwrap();
    }
    let bad = std::fs::read_dir(&notes).unwrap().next().unwrap().unwrap().path();
    std::fs::write(&bad, [0xff]).unwrap();
    for _ in 0..2 { assert_eq!(s.list().len(), 2); }
    assert_eq!(std::fs::read(&bad).unwrap(), [0xff]);
    assert!(s.warnings.iter().any(|w| w.contains(bad.file_name().unwrap().to_str().unwrap())));
}

#[test]
fn tree_refresh_keeps_conflict_baselines_and_cannot_recreate_removed_notes() {
    let lib = Library::new(); let mut s = lib.open(); let mut peer = lib.open();
    let id = s.create_from(&doc("Same")).unwrap();
    let other = s.create_from(&doc("Same")).unwrap();
    let mut stale = s.load_for_edit(&id, false).unwrap();
    peer.delete(&id).unwrap();
    let mut worker = s.tree_writer();
    worker.delete(&other).unwrap();
    s.receive_tree(worker);
    assert!(s.edit_baseline(&id).is_some());
    peer.restore(&id).unwrap();
    let mut current = peer.load_for_edit(&id, false).unwrap();
    current.blocks = vec![crate::model::Block::text("New")];
    peer.save_for_edit(&id, &current).unwrap();
    std::fs::create_dir_all(lib.0.join("Drawings")).unwrap();
    std::fs::write(lib.0.join("Drawings/one.excalidraw"), b"{}").unwrap();
    stale.blocks = docxml::parse(r#"<drawing path="Drawings/one.excalidraw"/>"#).unwrap().blocks;
    for _ in 0..3 { assert!(s.save_for_edit(&id, &stale).is_err()); }
    assert!(!lib.0.join("Drawings").join(&id).exists());
    assert_eq!(s.load(&id).unwrap().plain_text(), "New");
    s.forget_loaded(&id);
    assert!(s.save_for_edit(&id, &stale).is_err());
    s.load_for_edit(&id, false).unwrap();
    peer.delete(&id).unwrap();
    peer.permanently_delete(&id).unwrap();
    assert!(s.save(&id, &stale).is_err());
    assert!(!lib.0.join(format!("Notes/{id}.xml")).exists());
    assert!(s.list().is_empty());
}

#[test]
fn stale_undo_cannot_split_a_new_trash_group() {
    let lib = Library::new(); let mut s = lib.open(); let mut peer = lib.open();
    let q = s.create_from(&doc("Q")).unwrap();
    let x = s.create_from(&doc("X")).unwrap();
    let journal = s.track_file_changes();
    s.delete(&x).unwrap();
    let old = journal.take();
    peer.restore(&x).unwrap();
    peer.set_parent(&x, Some(&q)).unwrap();
    let c = peer.create_from_in(&doc("C"), Some(&x)).unwrap();
    peer.delete(&q).unwrap();
    assert!(s.apply_file_history(&old, false).is_err());
    let mut fresh = lib.open();
    assert!(fresh.list().is_empty());
    assert_eq!(fresh.list_trash_in(Some(&q))[0].id, x);
    assert_eq!(fresh.list_trash_in(Some(&x))[0].id, c);
}

#[test]
fn missing_assets_do_not_block_adoption_of_other_files() {
    let lib = Library::new(); let mut s = lib.open();
    let dir = lib.0.join("Notes");
    for name in ["a.xml", "b.xml", "c.xml"] { std::fs::write(dir.join(name), "<title>Valid</title>").unwrap(); }
    let first = std::fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
    std::fs::write(first, format!(r#"<img path="Images/{}/missing.png"/>"#, uuid::Uuid::new_v4())).unwrap();
    assert_eq!(s.list().len(), 2);
    assert!(!s.take_warnings().is_empty());
    assert_eq!(s.list().len(), 2);
}

#[test]
fn batch_import_relinks_forward_and_reverse_mentions_by_source_path() {
    let lib = Library::new(); let mut s = lib.open();
    let src = lib.0.join("src");
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::write(src.join("a.xml"), r#"<p><cite type="doc" href="sub/b.xml">B</cite><cite type="doc" href="outside.xml">External</cite></p>"#).unwrap();
    std::fs::write(src.join("sub/b.xml"), r#"<p><cite type="doc" href="../a.xml">A</cite></p>"#).unwrap();
    std::fs::write(src.join("b.xml"), "<title>Different B</title>").unwrap();
    s.begin_batch().unwrap();
    let a = s.import(&src.join("a.xml")).unwrap();
    s.import(&src.join("b.xml")).unwrap();
    let b = s.batch(|s| s.import(&src.join("sub/b.xml"))).unwrap().unwrap();
    s.end_batch().unwrap();
    let fresh = lib.open();
    let links = fresh.load(&a).unwrap().doc_links();
    assert_eq!(links[0].target, b);
    assert_eq!(links[1].target, "outside.xml");
    assert_eq!(fresh.load(&b).unwrap().doc_links()[0].target, a);
    assert!(s.list().iter().any(|e| e.links.iter().any(|l| l.target == b)));
}

#[test]
fn stale_restore_undo_cannot_hide_a_child_under_an_active_parent() {
    let lib = Library::new(); let mut s = lib.open(); let mut peer = lib.open();
    let p = s.create_from(&doc("P")).unwrap();
    let x = s.create_from_in(&doc("X"), Some(&p)).unwrap();
    let c = s.create_from_in(&doc("C"), Some(&x)).unwrap();
    s.delete(&p).unwrap();
    let journal = s.track_file_changes();
    s.restore(&c).unwrap();
    let old = journal.take();
    peer.restore(&x).unwrap();
    assert!(s.apply_file_history(&old, false).is_err());
    assert_eq!(s.list().len(), 2);
    assert_eq!(s.list_trash()[0].id, p);
    assert!(s.trash_meta(&c).is_none());
}

#[test]
fn batch_import_skips_conflicting_body_and_still_relinks_other_notes() {
    let lib = Library::new(); let mut s = lib.open();
    let src = lib.0.join("src");
    std::fs::create_dir_all(&src).unwrap();
    for name in ["a.xml", "c.xml"] {
        std::fs::write(src.join(name), r#"<p><cite type="doc" href="b.xml">B</cite></p>"#).unwrap();
    }
    std::fs::write(src.join("b.xml"), "<title>B</title>").unwrap();
    s.begin_batch().unwrap();
    let a = s.import(&src.join("a.xml")).unwrap();
    let c = s.import(&src.join("c.xml")).unwrap();
    let b = s.import(&src.join("b.xml")).unwrap();
    s.save(&a, &doc("Edited")).unwrap();
    assert!(s.end_batch().is_err());
    let fresh = lib.open();
    assert_eq!(fresh.load(&a).unwrap().title.text, "Edited");
    assert_eq!(fresh.load(&c).unwrap().doc_links()[0].target, b);
}
