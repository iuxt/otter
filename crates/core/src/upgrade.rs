//! Explicit local migration. Normal reads, saves and remote trees require metadata.json.
use super::*;
use anyhow::ensure;
use crate::git::safe_path;
use std::fs;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestUpgrade { QuietV5, OtterV6 }

impl ManifestUpgrade {
    pub(crate) const SOURCES: [Self; 2] = [Self::QuietV5, Self::OtterV6];
    pub fn filename(self) -> &'static str {
        match self { Self::QuietV5 => "quiet.json", Self::OtterV6 => "otter.json" }
    }

    pub fn is_previous(path: &str) -> bool { Self::SOURCES.iter().any(|source| source.filename() == path) }

    fn source(root: &Path) -> Result<Option<Self>> {
        if safe_path(root, FILE)?.try_exists()? { return Ok(None) }
        let mut found = None;
        for source in Self::SOURCES {
            if safe_path(root, source.filename())?.try_exists()? {
                ensure!(found.is_none(), "存在多份旧清单，无法确定要升级的文档库");
                found = Some(source);
            }
        }
        Ok(found)
    }

    pub fn detect(root: &Path) -> Result<Option<Self>> {
        let source = Self::source(root)?;
        if let Some(source) = source { source.read(root)?; }
        Ok(source)
    }

    // Change only the top-level number. Keep unknown options, timestamps and whitespace intact.
    pub(crate) fn convert(self, mut bytes: Vec<u8>) -> Result<Vec<u8>> {
        Manifest::check_size(bytes.len())?;
        if self == Self::QuietV5 {
            #[derive(Deserialize)]
            struct Header<'a> { #[serde(borrow)] version: &'a serde_json::value::RawValue }
            let header: Header = serde_json::from_slice(&bytes).context("旧版文档库清单无效")?;
            ensure!(header.version.get() == "5", "只能升级第 5 版 quiet.json 清单");
            let offset = header.version.get().as_ptr() as usize - bytes.as_ptr() as usize;
            bytes[offset] = b'6';
        }
        Manifest::parse(&bytes).context("旧版文档库清单无效")?;
        Ok(bytes)
    }

    fn read(self, root: &Path) -> Result<Vec<u8>> {
        let path = safe_path(root, self.filename())?;
        ensure!(path.is_file(), "旧版文档库清单无效");
        self.convert(read_bounded(&path, crate::manifest::MAX_BYTES as u64)?)
    }

    /// After confirmation, recheck the selected source under both versions' write locks.
    pub fn apply(self, root: &Path) -> Result<()> {
        let _lock = Store::lock(root)?;
        let _old_lock = if self == Self::QuietV5 && safe_path(root, ".quiet")?.is_dir() {
            Some(Store::lock_at(root, ".quiet/.lock")?)
        } else { None };
        ensure!(Self::source(root)? == Some(self), "升级期间清单已更改，请重试");
        let target = safe_path(root, FILE)?;
        let source = safe_path(root, self.filename())?;
        let backup = safe_path(root, &format!("{INTERNAL}/{}.bak", self.filename()))?;
        ensure!(!backup.try_exists()?, "清单备份已存在，未覆盖");
        let bytes = self.read(root)?;
        if safe_path(root, ".git")?.is_dir() { crate::git::write_rules(root, &[".gitignore"])?; }
        write_atomic_after(&target, &bytes, || {
            ensure!(Self::source(root)? == Some(self) && self.read(root)? == bytes, "升级期间清单已更改，请重试");
            Ok(())
        })?;
        // The original stays in place until the new file is durable.
        if let Err(e) = fs::rename(source, backup) {
            if fs::read(&target).is_ok_and(|current| current == bytes) { fs::remove_file(target)?; }
            return Err(e.into())
        }
        Ok(())
    }
}
