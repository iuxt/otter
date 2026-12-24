//! Permanent deletion of a trashed branch and its UUID-owned files.
use super::*;
use crate::git::safe_path;
use std::{fs, io::ErrorKind};

const PENDING: &str = ".otter/purge";
const COMMITTED: &str = "committed-";

fn purge_paths<'a>(id: &'a str, body: &'a str) -> impl Iterator<Item = (String, String, bool)> + 'a {
    [(body.to_string(), "body", false)].into_iter()
        .chain(RESOURCE_DIRS.into_iter().map(move |dir| (format!("{dir}/{id}"), dir, true)))
        .chain(["history", "history-trash"].into_iter().map(move |dir| (format!("{INTERNAL}/{dir}/{id}"), dir, true)))
        .map(move |(source, name, dir)| (source, format!("{PENDING}/{id}/{name}"), dir))
}

fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn move_path(from: &Path, to: &Path) -> Result<()> {
    fs::rename(from, to).with_context(|| format!("无法移动文件：{} → {}", from.display(), to.display()))?;
    sync_dir(to.parent().unwrap())?;
    if from.parent() != to.parent() { sync_dir(from.parent().unwrap())?; }
    Ok(())
}

impl Store {
    /// Stage files on the same volume before publishing the manifest. Its
    /// atomic replacement decides whether to roll back or finish on restart.
    pub fn permanently_delete(&mut self, id: &str) -> Result<Vec<String>> {
        let _lock = self.begin_write()?;
        let ids = self.trash_group(id)?;
        let mut paths = vec![];
        let mut trash = self.trash.clone();
        for id in &ids {
            let saved = trash.remove(id).unwrap();
            for (source, staged, dir) in purge_paths(id, &saved.meta.rel) {
                let source = safe_path(&self.root, &source)?;
                let meta = match source.symlink_metadata() {
                    Ok(meta) => meta,
                    Err(e) if e.kind() == ErrorKind::NotFound => continue,
                    Err(e) => return Err(e.into()),
                };
                anyhow::ensure!(if dir { meta.is_dir() } else { meta.is_file() }, "文档路径类型无效：{}", source.display());
                paths.push((source, safe_path(&self.root, &staged)?));
            }
        }
        let publish = (|| -> Result<()> {
            for (from, to) in paths {
                let dir = to.parent().unwrap();
                fs::create_dir_all(dir)?;
                sync_dir(&self.internal())?;
                sync_dir(dir.parent().unwrap())?;
                move_path(&from, &to)?;
            }
            self.commit_virtual_metadata(self.index.clone(), trash)
        })();
        let cleanup = self.recover_purge(&self.manifest);
        match (publish, cleanup) {
            (Err(error), Err(cleanup)) => return Err(error.context(format!("无法恢复待删除的文件：{cleanup:#}"))),
            (Err(error), Ok(warnings)) => { self.warnings.extend(warnings); return Err(error); },
            (Ok(()), Err(e)) => self.warnings.push(format!("无法清理待删除的文件：{e:#}")),
            (Ok(()), Ok(warnings)) => self.warnings.extend(warnings),
        }
        for id in &ids { self.forget_loaded(id); }
        Ok(ids)
    }

    pub(super) fn recover_purge(&self, manifest: &Manifest) -> Result<Vec<String>> {
        let pending = safe_path(&self.root, PENDING)?;
        let dirs = match fs::read_dir(&pending) {
            Ok(dirs) => dirs.collect::<std::io::Result<Vec<_>>>()?,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let bodies: HashMap<_, _> = manifest.trash.iter().map(|t| (t.id.as_str(), &t.filename))
            .chain(manifest.notes.iter().map(|n| (n.id.as_str(), &n.filename))).collect();
        let mut warnings = vec![];
        for entry in dirs {
            let name = entry.file_name(); let name = name.to_str().unwrap_or_default();
            let committed = name.strip_prefix(COMMITTED);
            let id = committed.unwrap_or(name);
            anyhow::ensure!(uuid::Uuid::parse_str(id).is_ok_and(|u| u.to_string() == id) && entry.file_type()?.is_dir(),
                "待删除目录无效：{}", entry.path().display());
            if committed.is_none() && let Some(filename) = bodies.get(id) {
                for (source, staged, _) in purge_paths(id, &format!("{NOTES}/{filename}")) {
                    let staged = safe_path(&self.root, &staged)?;
                    if !staged.try_exists()? { continue; }
                    let source = safe_path(&self.root, &source)?;
                    anyhow::ensure!(!source.try_exists()?, "待恢复文件的原路径已存在：{}", source.display());
                    move_path(&staged, &source)?;
                }
                fs::remove_dir(entry.path())?;
            } else {
                // Mark committed data before removing it. A later Git operation
                // can reintroduce the UUID even if cleanup has to be retried.
                let path = if committed.is_some() { entry.path() } else {
                    let path = pending.join(format!("{COMMITTED}{}", uuid::Uuid::new_v4()));
                    move_path(&entry.path(), &path)?;
                    path
                };
                if let Err(e) = fs::remove_dir_all(&path) {
                    warnings.push(format!("无法清理待删除的文件：{}：{e}", path.display()));
                }
            }
        }
        sync_dir(&pending)?;
        if warnings.is_empty() {
            fs::remove_dir(&pending)?;
            sync_dir(&self.internal())?;
        }
        Ok(warnings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_purge_recovers_using_the_published_manifest() {
        let root = std::env::temp_dir().join(format!("otter-purge-test-{}", uuid::Uuid::new_v4()));
        let mut store = Store::open_at(root.clone()).unwrap();
        let id = store.create_from(&Document::default()).unwrap();
        let body = store.file_path(&id).unwrap(); let bytes = fs::read(&body).unwrap();
        store.delete(&id).unwrap();
        let stage = root.join(PENDING).join(&id);
        fs::create_dir_all(&stage).unwrap();
        fs::rename(&body, stage.join("body")).unwrap();
        let mut reopened = Store::open_at(root.clone()).unwrap();
        assert_eq!(reopened.list_trash()[0].id, id); assert_eq!(fs::read(&body).unwrap(), bytes);
        assert!(!stage.exists());

        fs::create_dir_all(&stage).unwrap();
        fs::rename(&body, stage.join("body")).unwrap();
        save_json(&root.join(FILE), &Manifest::default()).unwrap();
        let mut reopened = Store::open_at(root.clone()).unwrap();
        assert!(reopened.list().is_empty()); assert!(reopened.list_trash().is_empty());
        assert!(!body.exists()); assert!(!stage.exists());

        let new_id = reopened.create_from(&Document::default()).unwrap();
        let stage = root.join(PENDING).join(format!("{COMMITTED}{new_id}"));
        fs::create_dir_all(&stage).unwrap();
        fs::write(stage.join("body"), b"Old staged body").unwrap();
        assert_eq!(reopened.list()[0].id, new_id);
        assert_eq!(fs::read(reopened.file_path(&new_id).unwrap()).unwrap(), bytes);
        assert!(!stage.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn purge_rejects_symlinked_owner_without_touching_the_branch() {
        let root = std::env::temp_dir().join(format!("otter-purge-links-{}", uuid::Uuid::new_v4()));
        let mut store = Store::open_at(root.clone()).unwrap();
        let id = store.create_from(&Document::default()).unwrap();
        let body = store.file_path(&id).unwrap(); store.delete(&id).unwrap();
        let other = root.join("Other"); fs::create_dir(&other).unwrap(); fs::write(other.join("keep"), b"keep").unwrap();
        fs::create_dir(root.join(IMAGE)).unwrap();
        std::os::unix::fs::symlink(&other, root.join(IMAGE).join(&id)).unwrap();
        assert!(store.permanently_delete(&id).is_err());
        assert_eq!(store.list_trash()[0].id, id); assert!(body.is_file());
        assert_eq!(fs::read(other.join("keep")).unwrap(), b"keep");
        fs::remove_dir_all(root).unwrap();
    }
}
