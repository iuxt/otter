//! The shared document tree and trash, with fixed Notes/<UUID> files.
use super::*;
use crate::manifest::Deleted;

#[derive(serde::Serialize, serde::Deserialize)]
struct Adoption { source: String, destination: String, id: String }

impl Store {
    pub(super) fn manifest_title(&self, id: &str, doc: &mut Document) {
        if let Some(meta) = self.index.get(id).or_else(|| self.trash.get(id).map(|t| &t.meta)) && let Some(title) = &meta.name && doc.title.text != *title {
            doc.title = crate::model::RichText::plain(title);
        }
    }

    pub(super) fn read_manifest(root: &Path) -> Result<Manifest> {
        let path = crate::git::safe_path(root, FILE)?;
        std::fs::read(&path).map_err(anyhow::Error::from).and_then(|b| Manifest::parse(&b))
            .with_context(|| format!("无法载入文档库清单 {}", path.display()))
    }

    pub(super) fn reload_virtual(&mut self) -> Result<()> {
        let path = crate::git::safe_path(&self.root, FILE)?;
        let reading = || format!("无法载入文档库清单 {}", path.display());
        let bytes = std::fs::read(&path).with_context(reading)?;
        let mut cache = self.manifest_cache.borrow_mut();
        // Other instances and external editors can change metadata.json. Compare the
        // current bytes under the write lock before reusing a validated manifest.
        let manifest = if let Some(cached) = cache.as_ref().filter(|cached| cached.bytes == bytes) {
            cached.manifest.clone()
        } else {
            let manifest = Arc::new(Manifest::parse(&bytes).with_context(reading)?);
            *cache = Some(ManifestCache { bytes, manifest: manifest.clone() });
            manifest
        };
        for warning in self.recover_purge(&manifest)? {
            if !self.warnings.contains(&warning) { self.warnings.push(warning); }
        }
        let local = self.read_local();
        let mut index = manifest.index();
        for (id, m) in &mut index { m.opened = local.opened.get(id).copied().unwrap_or(0); }
        std::fs::create_dir_all(crate::git::safe_path(&self.root, NOTES)?).context("无法创建或打开文档库正文目录 Notes")?;
        // Git can move notes between the two lists without going through delete/restore.
        for id in self.trash.keys().filter(|id| index.contains_key(*id)) {
            crate::versions::restore_from_trash(&self.history_base(), id);
        }
        for t in &manifest.trash {
            if self.index.contains_key(&t.id) { crate::versions::move_to_trash(&self.history_base(), &t.id); }
        }
        self.index = index;
        self.trash = manifest.trash.iter().map(|t| (t.id.clone(), Trashed { meta: Manifest::deleted_meta(t), deleted: t.deleted, root: t.root.clone() })).collect();
        self.manifest = manifest;
        Ok(())
    }

    pub(super) fn virtual_manifest_for(&self, index: &HashMap<String, Meta>, trash: &HashMap<String, Trashed>) -> Manifest {
        let deleted = trash.iter().map(|(id, t)| Deleted {
            id: id.clone(), title: t.meta.name.clone().unwrap_or_default(),
            filename: format!("{id}.xml"), parent: t.meta.parent.clone(),
            created: t.meta.created, modified: t.meta.modified, deleted: t.deleted, root: t.root.clone(),
            options: crate::manifest::Options::of(&t.meta),
            extra: BTreeMap::new(),
        });
        self.manifest.update(index, deleted)
    }

    pub(super) fn save_virtual(&self) -> Result<()> {
        let manifest = Arc::new(self.virtual_manifest_for(&self.index, &self.trash));
        manifest.validate()?;
        self.write_virtual_manifest(&crate::git::safe_path(&self.root, FILE)?, manifest, || Ok(()))?;
        self.save_local(&self.local_state())
    }

    fn write_virtual_manifest(&self, path: &Path, manifest: Arc<Manifest>, before_replace: impl FnOnce() -> Result<()>) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(manifest.as_ref())?;
        Manifest::check_size(bytes.len())?;
        if std::fs::read(path).is_ok_and(|old| old == bytes) { before_replace()?; }
        else { write_atomic_after(path, &bytes, before_replace)?; }
        self.manifest_cache.replace(Some(ManifestCache { bytes, manifest }));
        Ok(())
    }

    pub(super) fn list_virtual(&mut self, locked: bool) -> Vec<Entry> {
        if locked && let Err(error) = self.adopt_virtual_notes() { self.warnings.push(format!("读取正文目录失败：{error}")); }
        let mut out = vec![]; let mut reparsed = false;
        let mut ids: Vec<_> = self.index.keys().cloned().collect(); ids.sort();
        for id in ids {
            let meta = self.index[&id].clone();
            let path = self.path(&id);
            let stamp = std::fs::metadata(&path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
            let parsed = self.parsed.get(&id).filter(|c| stamp == Some((c.0, c.1))).map(|c| c.2.clone())
                .or_else(|| std::fs::read_to_string(&path).ok().and_then(|text| {
                    let doc = self.parse_doc(&id, &text).ok()?;
                    let parsed = Parsed { title: doc.title.text.clone(), icon: doc.icon.clone(), body: doc.plain_text().into(), reminders: doc.reminders(), links: doc.doc_links() };
                    if let Some((time, len)) = stamp { self.parsed.insert(id.clone(), (time, len, parsed.clone())); reparsed = true; }
                    Some(parsed)
                })).unwrap_or_default();
            let title = meta.name.clone().unwrap_or(parsed.title);
            out.push(Entry { id, meta, title, icon: parsed.icon, body: parsed.body, reminders: parsed.reminders, links: parsed.links });
        }
        let cached = self.parsed.len();
        let seen: HashSet<_> = out.iter().map(|e| e.id.as_str()).collect();
        self.parsed.retain(|id, _| seen.contains(id.as_str()));
        if reparsed || self.parsed.len() != cached { let _ = self.save_parsed(); }
        out
    }

    fn adopt_virtual_notes(&mut self) -> Result<()> {
        let journal = crate::git::safe_path(&self.root, ".otter/adoption.json")?;
        if journal.exists() {
            let pending: Adoption = serde_json::from_slice(&std::fs::read(&journal)?)?;
            let source = crate::git::safe_path(&self.root, &pending.source)?;
            let destination = crate::git::safe_path(&self.root, &pending.destination)?;
            anyhow::ensure!(source.parent() == Some(self.root.join(NOTES).as_path()) && destination.parent() == source.parent(), "自动收录记录中的路径无效");
            let committed = self.index.get(&pending.id).or_else(|| self.trash.get(&pending.id).map(|t| &t.meta)).is_some_and(|m| m.rel == pending.destination);
            if !committed {
                if destination.exists() {
                    anyhow::ensure!(!source.exists(), "自动收录的原文件已存在，无法恢复：{}", source.display());
                    std::fs::rename(&destination, &source)?;
                    #[cfg(unix)]
                    std::fs::File::open(self.root.join(NOTES))?.sync_all()?;
                } else { anyhow::ensure!(source.exists(), "自动收录的正文文件不存在"); }
            }
            std::fs::remove_file(&journal)?;
        }
        let mut known: HashSet<_> = self.index.values().map(|m| m.rel.clone())
            .chain(self.manifest.trash.iter().map(Deleted::body_rel)).collect();
        for entry in std::fs::read_dir(self.root.join(NOTES))? {
            let entry = entry?;
            anyhow::ensure!(!entry.file_type()?.is_symlink(), "正文文件不能使用符号链接");
            if !entry.file_type()?.is_file() { continue }
            let name = entry.file_name().into_string().map_err(|_| anyhow::anyhow!("正文文件名不是 UTF-8"))?;
            if !name.ends_with(".xml") { continue }
            if known.contains(&format!("{NOTES}/{name}")) { continue }
            let stem = Path::new(&name).file_stem().unwrap().to_string_lossy().into_owned();
            let id = uuid::Uuid::parse_str(&stem).map(|u| u.to_string()).unwrap_or_else(|_| uuid::Uuid::new_v4().to_string());
            anyhow::ensure!(!self.index.contains_key(&id) && !self.trash.contains_key(&id), "正文 UUID 冲突，未覆盖：{id}");
            let doc = match std::fs::read_to_string(entry.path()).map_err(anyhow::Error::from).and_then(|text| docxml::parse(&text)) {
                Ok(doc) => doc,
                Err(error) => {
                    let warning = format!("无法收录正文 {name}：{error}");
                    if !self.warnings.contains(&warning) { self.warnings.push(warning); }
                    continue;
                }
            };
            let title = doc.title.text.clone();
            let rel = format!("{NOTES}/{id}.xml");
            match assets::normalize_assets(&self.root, &id, &doc, false) {
                Ok(std::borrow::Cow::Owned(doc)) => write_atomic(&entry.path(), docxml::serialize(&doc).as_bytes())?,
                Ok(_) => {}
                Err(error) => {
                    let warning = format!("无法收录正文 {name}：{error}");
                    if !self.warnings.contains(&warning) { self.warnings.push(warning); }
                    continue;
                }
            }
            if rel != format!("{NOTES}/{name}") {
                let to = self.uuid_rel(NOTES, &id, "xml")?;
                let pending = Adoption { source: format!("{NOTES}/{name}"), destination: rel.clone(), id: id.clone() };
                std::fs::create_dir_all(journal.parent().context("自动收录记录目录不存在")?)?;
                write_atomic(&journal, &serde_json::to_vec(&pending)?)?;
                std::fs::rename(entry.path(), self.abs(&to))?;
                #[cfg(unix)]
                std::fs::File::open(self.root.join(NOTES))?.sync_all()?;
            }
            let t = now();
            let mut index = self.index.clone();
            known.insert(rel.clone());
            index.insert(id, Meta { created: t, modified: t, name: Some(title), rel, ..Default::default() });
            self.commit_virtual_metadata(index, self.trash.clone())?;
            if journal.exists() { std::fs::remove_file(&journal)?; }
        }
        Ok(())
    }

    pub(super) fn check_body(&self, meta: &Meta) -> Result<()> {
        anyhow::ensure!(crate::git::safe_path(&self.root, &meta.rel)?.is_file(), "正文文件不存在：{}", meta.rel);
        Ok(())
    }

    pub(super) fn trash_virtual(&mut self, items: &[(String, Option<String>)]) -> Result<()> {
        let mut index = self.index.clone(); let mut trash = self.trash.clone(); let mut before = vec![];
        let deleted = now();
        for (id, root) in items {
            let meta = index.remove(id).context("文档不存在")?;
            self.check_body(&meta)?;
            before.push((id.clone(), self.file_state(id)));
            anyhow::ensure!(!trash.contains_key(id), "回收站 UUID 冲突，未覆盖");
            trash.insert(id.clone(), Trashed { meta, deleted, root: root.clone() });
        }
        self.commit_virtual_metadata(index, trash)?;
        for (id, state) in before {
            self.forget_loaded(&id);
            crate::versions::move_to_trash(&self.history_base(), &id);
            self.record_delta(&id, state, self.trash.get(&id).cloned());
        }
        Ok(())
    }

    pub(super) fn commit_virtual_metadata(&mut self, index: HashMap<String, Meta>, trash: HashMap<String, Trashed>) -> Result<()> {
        self.commit_virtual_metadata_after(index, trash, || Ok(()))
    }

    // Stage the validated manifest before replacing the body. A failed manifest
    // rename must leave both the previous body and the editing baseline intact.
    pub(super) fn restore_virtual_body(&mut self, id: &str, meta: Meta, previous: &str, xml: &str) -> Result<()> {
        let path = crate::git::safe_path(&self.root, &meta.rel)?;
        let mut index = self.index.clone();
        index.insert(id.to_string(), meta);
        let mut replacing = false;
        let result = self.commit_virtual_metadata_after(index, self.trash.clone(), || {
            if previous != xml {
                write_atomic_after(&path, xml.as_bytes(), || {
                    anyhow::ensure!(std::fs::read(&path)? == previous.as_bytes(), "文档已被另一个实例修改，未覆盖磁盘内容。请另存副本或重新载入磁盘版本");
                    replacing = true;
                    Ok(())
                })?;
            }
            Ok(())
        });
        if let Err(error) = result {
            if replacing && std::fs::read(&path)? == xml.as_bytes() {
                write_atomic(&path, previous.as_bytes()).with_context(|| format!("恢复历史失败，无法还原正文：{error}"))?;
            }
            return Err(error);
        }
        Ok(())
    }

    fn commit_virtual_metadata_after(&mut self, index: HashMap<String, Meta>, trash: HashMap<String, Trashed>, before_replace: impl FnOnce() -> Result<()>) -> Result<()> {
        self.sync_batch_dirs()?;
        let after = Arc::new(self.virtual_manifest_for(&index, &trash)); after.validate()?;
        let mut prepared = false;
        if let Err(error) = self.write_virtual_manifest(&crate::git::safe_path(&self.root, FILE)?, after.clone(), || {
            before_replace()?;
            prepared = true;
            Ok(())
        }) {
            // A directory sync can fail after a successful rename.
            let committed = prepared && std::fs::read(self.root.join(FILE)).is_ok_and(|b| Manifest::parse(&b).is_ok_and(|m| m == *after));
            if !committed { return Err(error) }
        }
        self.index = index; self.trash = trash; self.manifest = after;
        self.batch.index.set(false);
        if let Err(error) = self.save_local(&self.local_state()) { self.warnings.push(format!("无法保存本机状态：{error}")); }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_adoption_restores_original_xml_title() {
        let root = std::env::temp_dir().join(format!("otter-adoption-{}", uuid::Uuid::new_v4()));
        let mut store = Store::open_at(root.clone()).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let source = "Notes/Original title.xml".to_string();
        let destination = format!("Notes/{id}.xml");
        std::fs::write(root.join(&source), "<title>Original title</title><p>Some text</p>").unwrap();
        let journal = root.join(".otter/adoption.json");
        std::fs::create_dir_all(journal.parent().unwrap()).unwrap();
        write_atomic(&journal, &serde_json::to_vec(&Adoption { source: source.clone(), destination: destination.clone(), id }).unwrap()).unwrap();
        std::fs::rename(root.join(&source), root.join(&destination)).unwrap();
        let entries = store.list();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "Original title");
        assert!(!journal.exists());
        assert!(!root.join(source).exists());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn failed_adoption_manifest_write_keeps_xml_title() {
        let root = std::env::temp_dir().join(format!("otter-adoption-failure-{}", uuid::Uuid::new_v4()));
        let mut store = Store::open_at(root.clone()).unwrap();
        std::fs::write(root.join("Notes/Original title.xml"), "<title>Original title</title><p>Some text</p>").unwrap();
        let manifest = root.join(FILE); let saved = root.join("saved-manifest.json");
        std::fs::rename(&manifest, &saved).unwrap(); std::fs::create_dir(&manifest).unwrap();
        assert!(store.adopt_virtual_notes().is_err());
        std::fs::remove_dir(&manifest).unwrap(); std::fs::rename(&saved, &manifest).unwrap();
        let entries = store.list();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "Original title");
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn failed_manifest_publish_preserves_bodies_and_trash_state() {
        for restoring in [false, true] {
            let root = std::env::temp_dir().join(format!("otter-trash-metadata-{}", uuid::Uuid::new_v4()));
            let mut store = Store::open_at(root.clone()).unwrap(); let id = store.create_from(&Document::default()).unwrap();
            let path = store.path(&id); let body = std::fs::read(&path).unwrap(); let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
            if restoring { store.delete(&id).unwrap(); }
            let file = root.join(FILE); let saved = root.join("saved-manifest.json");
            let bytes = std::fs::read(&file).unwrap();
            // Block the replacement after the store has read the current manifest.
            std::fs::rename(&file, &saved).unwrap(); std::fs::create_dir(&file).unwrap();
            let result = if restoring { store.restore_under_lock(&id).map(|_| ()) } else { store.trash_virtual(&[(id.clone(), None)]) };
            assert!(result.is_err()); assert_eq!(store.trash.contains_key(&id), restoring); assert_eq!(store.index.contains_key(&id), !restoring);
            assert_eq!(std::fs::read(&saved).unwrap(), bytes); assert!(file.is_dir());
            assert_eq!(std::fs::read(&path).unwrap(), body); assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), stamp);
            std::fs::remove_dir(&file).unwrap(); std::fs::rename(&saved, &file).unwrap();
            let mut reopened = Store::open_at(root.clone()).unwrap();
            assert_eq!(reopened.list_trash().len(), usize::from(restoring)); assert_eq!(reopened.list().len(), usize::from(!restoring));
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}
