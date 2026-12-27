//! Local assets belong to the UUID of the document that uses them.

use super::{DRAWING, FILES, IMAGE, NOTES, Store, image_path_in, write_atomic, write_atomic_with};
use crate::model::{Block, BlockKind, Document, InlineKind, RichText};
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

pub(super) fn owned_asset_path(path: &str, directory: &str, id: &str) -> bool {
    let mut parts = path.splitn(3, '/');
    parts.next() == Some(directory) && parts.next() == Some(id) && parts.next().is_some_and(|name| !name.is_empty())
}

pub(super) fn asset_file(root: &Path, directory: &str, id: &str, name: &str) -> Result<(String, PathBuf)> {
    anyhow::ensure!(uuid::Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id), "资源目录必须使用文档 UUID");
    let relative = format!("{directory}/{id}/{name}");
    let path = crate::git::safe_path(root, &relative)?;
    Ok((relative, path))
}

pub fn write_image(root: &Path, id: &str, name: &str, bytes: &[u8]) -> Result<String> {
    let (relative, path) = asset_file(root, IMAGE, id, name)?;
    std::fs::create_dir_all(path.parent().unwrap())?;
    if !std::fs::read(&path).is_ok_and(|current| current == bytes) { write_atomic(&path, bytes)?; }
    Ok(relative)
}

pub fn copy_attachment(root: &Path, id: &str, path: &Path) -> Result<String> {
    AssetCopies::new(root, id, true).copy_file(FILES, path)
}

/// Identify Markdown links to managed assets while leaving ordinary local links alone.
pub fn markdown_asset_dir(link: &str) -> Option<&'static str> {
    let target = link.split(['#', '?']).next()?;
    let decoded;
    let link = if target.contains('%') { decoded = crate::markdown::percent_decode(target); &decoded } else { target };
    let link = link.strip_prefix("file://").unwrap_or(link);
    if link.contains("://") { return None; }
    let mut parts = link.split(['/', '\\']).rev();
    if parts.next()?.is_empty() { return None; }
    parts.find_map(|part| super::RESOURCE_DIRS.into_iter().find(|dir| part.eq_ignore_ascii_case(dir)))
}

pub fn linked_asset_path(root: &Path, link: &str) -> Option<PathBuf> {
    markdown_asset_dir(link)?;
    let decoded = crate::markdown::percent_decode(link.split(['#', '?']).next()?);
    let src = relative_asset_path(&decoded).unwrap_or(decoded);
    super::export_path_in(root, &src)
}

impl Store {
    pub fn copy_pasted_assets(root: &Path, id: &str, blocks: &mut [Block]) -> Result<()> {
        let mut copies = AssetCopies::new(root, id, true);
        if let Err(error) = copies.visit(blocks) { return Err(copies.rollback(error)) }
        Ok(())
    }

    pub(super) fn with_owned_assets<'a>(&self, id: &str, doc: &'a Document) -> Result<Cow<'a, Document>> {
        normalize_assets(&self.root, id, doc, false)
    }
}

pub(super) fn normalize_assets<'a>(root: &Path, id: &str, doc: &'a Document, strict: bool) -> Result<Cow<'a, Document>> {
    normalize_assets_at(root, id, doc, strict, None)
}

pub(super) fn normalize_assets_at<'a>(root: &Path, id: &str, doc: &'a Document, strict: bool, source_dir: Option<&Path>) -> Result<Cow<'a, Document>> {
    let mut copies = AssetCopies::new(root, id, strict);
    copies.source_dir = source_dir;
    let needs_rewrite = |directory, src: &str| !src.is_empty() && !copies.owns(directory, src);
    let has_inline_assets = |text: &RichText| text.runs.iter().any(|run| {
        run.marks.inline.as_ref().and_then(|inline| inline.file()).is_some_and(|file| file.src_kind == "path" && needs_rewrite(FILES, &file.src))
            || run.marks.link.as_deref().is_some_and(|link| markdown_asset_dir(link).is_some()
                || source_dir.is_some() && crate::markdown::exported_attachment(link).is_some())
    });
    let mut needed = doc.cover.as_ref().is_some_and(|cover| needs_rewrite(IMAGE, &cover.src)) || has_inline_assets(&doc.title);
    doc.for_each_block(|b| {
        if needed { return; }
        needed = match &b.kind {
            BlockKind::Image { src, .. } => needs_rewrite(IMAGE, src),
            BlockKind::Drawing(drawing) => needs_rewrite(DRAWING, &drawing.source) || needs_rewrite(IMAGE, &drawing.preview),
            BlockKind::File(file) => file.src_kind == "path" && needs_rewrite(FILES, &file.src),
            _ => false,
        } || has_inline_assets(&b.text);
    });
    if !needed { return Ok(Cow::Borrowed(doc)); }
    let mut normalized = doc.clone();
    let result = (|| -> Result<bool> {
        let mut changed = copies.visit(&mut normalized.blocks)?;
        changed |= copies.visit_text(&mut normalized.title)?;
        if let Some(cover) = &mut normalized.cover && let Some(path) = copies.copy(IMAGE, &cover.src, false)? {
            cover.src = path;
            changed = true;
        }
        Ok(changed)
    })();
    match result {
        Ok(true) => Ok(Cow::Owned(normalized)),
        Ok(false) => Ok(Cow::Borrowed(doc)),
        Err(error) => Err(copies.rollback(error)),
    }
}

struct AssetCopies<'a> {
    root: &'a Path,
    id: &'a str,
    strict: bool,
    source_dir: Option<&'a Path>,
    copied: HashMap<(&'static str, PathBuf), String>,
    created: Vec<PathBuf>,
    directories: Vec<PathBuf>,
}

impl<'a> AssetCopies<'a> {
    fn new(root: &'a Path, id: &'a str, strict: bool) -> Self {
        Self { root, id, strict, source_dir: None, copied: HashMap::new(), created: vec![], directories: vec![] }
    }

    // A failed adoption may be retried on every directory scan. Never remove
    // reused content, or recursively remove a directory another writer now uses.
    fn rollback(self, mut error: anyhow::Error) -> anyhow::Error {
        for path in self.created.into_iter().rev() {
            if let Err(e) = std::fs::remove_file(&path) && e.kind() != std::io::ErrorKind::NotFound {
                error = error.context(format!("清理新增资源失败：{}：{e}", path.display()));
            }
        }
        for dir in self.directories.into_iter().rev() { let _ = std::fs::remove_dir(dir); }
        error
    }

    fn write_new(&mut self, target: &Path, write: impl FnOnce(&mut std::fs::File) -> Result<()>) -> Result<()> {
        let dir = target.parent().unwrap();
        let mut missing = vec![];
        for path in dir.ancestors() {
            if path == self.root || path.try_exists()? { break }
            missing.push(path);
        }
        if !missing.is_empty() {
            std::fs::create_dir_all(self.root)?;
            for path in missing.into_iter().rev() {
                match std::fs::create_dir(path) {
                    Ok(()) => self.directories.push(path.to_path_buf()),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        write_atomic_with(target, write, || {
            anyhow::ensure!(!target.try_exists()?, "资源已存在，未覆盖：{}", target.display());
            self.created.push(target.to_path_buf());
            Ok(())
        })
    }

    fn owns(&self, dir: &str, src: &str) -> bool {
        owned_asset_path(src, dir, self.id) && crate::git::safe_path(self.root, src).is_ok()
    }

    fn visit(&mut self, blocks: &mut [Block]) -> Result<bool> {
        let mut changed = false;
        for block in blocks {
            match &mut block.kind {
                BlockKind::Image { src_kind, src, .. } => if let Some(path) = self.copy(IMAGE, src, false)? {
                    *src = path;
                    *src_kind = "path".into();
                    changed = true;
                },
                BlockKind::File(file) if file.src_kind == "path" => changed |= self.rewrite(FILES, &mut file.src, false)?,
                BlockKind::Drawing(drawing) => {
                    changed |= self.rewrite(DRAWING, &mut drawing.source, self.strict)?;
                    changed |= self.rewrite(IMAGE, &mut drawing.preview, false)?;
                }
                BlockKind::Table(table) => for cell in table.rows.iter_mut().flatten() { changed |= self.visit(&mut cell.blocks)?; },
                _ => {}
            }
            changed |= self.visit_text(&mut block.text)?;
            changed |= self.visit(&mut block.children)?;
        }
        Ok(changed)
    }

    fn visit_text(&mut self, text: &mut RichText) -> Result<bool> {
        let mut changed = false;
        for run in &mut text.runs {
            if let Some(inline) = &mut run.marks.inline
                && let Some(file) = inline.file().filter(|file| file.src_kind == "path")
                && let Some(src) = self.copy(FILES, &file.src, false)? {
                let mut file = file.clone();
                file.src = src;
                *inline = crate::docxml::to_inline(InlineKind::File(file));
                changed = true;
            }
            let Some(link) = &mut run.marks.link else { continue };
            let target = link.split(['#', '?']).next().unwrap_or_default();
            let path = if let Some(directory) = markdown_asset_dir(link) {
                let decoded = crate::markdown::percent_decode(target);
                let asset = self.import_path(&decoded).map(|path| path.to_string_lossy().into_owned())
                    .or_else(|| relative_asset_path(&decoded)).unwrap_or(decoded);
                let path = self.copy(directory, &asset, false)?.unwrap_or(asset);
                if !owned_asset_path(&path, directory, self.id) { continue; }
                path
            } else if let Some(base) = self.source_dir && let Some(relative) = crate::markdown::exported_attachment(link) {
                // Only import a real sibling asset, never follow a symlink or fall back to the library.
                let source = crate::git::safe_path(base, &relative)?;
                if !source.is_file() { continue; }
                self.copy_path(FILES, source, false)?
            } else { continue };
            let updated = format!("{}{}", crate::markdown::asset_link_target(&path), &link[target.len()..]);
            if updated != *link { *link = updated; changed = true; }
        }
        Ok(changed)
    }

    fn rewrite(&mut self, directory: &'static str, src: &mut String, independent: bool) -> Result<bool> {
        let Some(path) = self.copy(directory, src, independent)? else { return Ok(false) };
        *src = path;
        Ok(true)
    }

    fn copy(&mut self, directory: &'static str, src: &str, independent: bool) -> Result<Option<String>> {
        if src.is_empty() { return Ok(None); }
        if directory == IMAGE && src.starts_with("data:image/") {
            let Some((bytes, ext)) = crate::data_images::inline_image(src) else { return Ok(None) };
            let hash = format!("{:x}", Sha256::digest(&bytes));
            let (relative, target) = self.content_target(IMAGE, &hash, "b64-", &format!(".{ext}"))?;
            if let Some(target) = target { self.write_new(&target, |file| Ok(file.write_all(&bytes)?))?; }
            return Ok(Some(relative));
        }
        if !independent && self.owns(directory, src) { return Ok(None); }
        if directory == DRAWING && src.starts_with("git-lfs:") {
            let bytes = super::read_drawing_asset(self.root, src, super::EXPORT_FILE_LIMIT)?;
            let (relative, target) = asset_file(self.root, DRAWING, self.id, &format!("{}.excalidraw", uuid::Uuid::new_v4()))?;
            self.write_new(&target, |file| Ok(file.write_all(&bytes)?))?;
            return Ok(Some(relative));
        }
        let imported = self.import_path(src);
        let normalized = relative_asset_path(src);
        let src = normalized.as_deref().unwrap_or(src);
        let direct = imported.or_else(|| image_path_in(self.root, src)).or_else(|| {
            (!src.contains([':', '/', '\\']) && (directory != IMAGE || Path::new(src).extension().is_some())).then(|| self.root.join(src))
        });
        let suffix = if direct.as_ref().is_some_and(|path| path.is_file()) { None } else { absolute_asset_suffix(src) };
        let path = suffix.as_ref().map(|path| self.root.join(path)).filter(|path| path.is_file()).or(direct);
        let foreign = explicit_owner(suffix.as_deref().unwrap_or(src)).is_some_and(|owner| owner != self.id);
        let Some(path) = path else {
            anyhow::ensure!(!foreign && !(self.strict && suffix.is_some()), "无法读取文档资源：{src}");
            return Ok(None);
        };
        let path = match path.canonicalize() {
            Ok(path) if path.is_file() => path,
            _ if self.strict || foreign => anyhow::bail!("无法读取文档资源：{}", path.display()),
            _ => return Ok(None),
        };
        let root = self.root.canonicalize()?;
        if !independent && let Ok(relative) = path.strip_prefix(root.join(directory).join(self.id)) {
            let relative = relative.iter().map(|part| part.to_string_lossy()).collect::<Vec<_>>().join("/");
            return asset_file(self.root, directory, self.id, &relative).map(|(relative, _)| Some(relative));
        }
        self.copy_path(directory, path, independent).map(Some)
    }

    fn copy_path(&mut self, directory: &'static str, path: PathBuf, independent: bool) -> Result<String> {
        let key = (directory, path);
        if !independent && let Some(relative) = self.copied.get(&key) { return Ok(relative.clone()); }
        let relative = self.copy_file(directory, &key.1).with_context(|| format!("无法复制文档资源：{}", key.1.display()))?;
        if !independent { self.copied.insert(key, relative.clone()); }
        Ok(relative)
    }

    fn import_path(&self, src: &str) -> Option<PathBuf> {
        let base = self.source_dir?;
        if src.contains(':') || Path::new(src).is_absolute() { return None; }
        base.join(src.replace('\\', "/")).canonicalize().ok().filter(|path| path.is_file())
    }

    fn copy_file(&mut self, directory: &str, path: &Path) -> Result<String> {
        let mut source = std::fs::File::open(path)?;
        anyhow::ensure!(source.metadata()?.is_file(), "资源不是普通文件");
        if directory == DRAWING {
            let ext = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("md")) { "excalidraw.md" } else { "excalidraw" };
            let (relative, target) = asset_file(self.root, directory, self.id, &format!("{}.{ext}", uuid::Uuid::new_v4()))?;
            self.write_new(&target, |file| { std::io::copy(&mut source, file)?; Ok(()) })?;
            return Ok(relative);
        }
        let hash = hash_file(&mut source)?;
        let ext = path.extension().and_then(|s| s.to_str()).filter(|ext| ext.len() <= 16 && ext.bytes().all(|b| b.is_ascii_alphanumeric())).unwrap_or("img");
        let suffix = if directory == FILES {
            let name = path.file_name().context("附件缺少文件名")?.to_string_lossy();
            let name = name.replace(['\\', ':', '?', '*', '<', '>', '|', '"'], "_");
            let name = name.trim_start_matches('.').trim_end_matches([' ', '.']);
            let name = if name.is_empty() { "file" } else { name };
            if name.len() <= 180 { format!("/{name}") } else { format!("/file.{ext}") }
        } else { format!(".{ext}") };
        let (relative, target) = self.content_target(directory, &hash, "", &suffix)?;
        let Some(target) = target else { return Ok(relative) };
        source.rewind()?;
        self.write_new(&target, |file| {
            let mut copied = Sha256::new();
            let mut buffer = [0; 64 * 1024];
            loop {
                let n = source.read(&mut buffer)?;
                if n == 0 { break; }
                file.write_all(&buffer[..n])?;
                copied.update(&buffer[..n]);
            }
            anyhow::ensure!(format!("{:x}", copied.finalize()) == hash, "复制期间原文件已修改");
            Ok(())
        })?;
        Ok(relative)
    }

    // An in-place edit can leave different bytes at the original content address.
    // Preserve that file and reuse the same alternate path on repeated restores.
    fn content_target(&self, directory: &str, hash: &str, prefix: &str, suffix: &str) -> Result<(String, Option<PathBuf>)> {
        let mut n = 0;
        loop {
            let name = if n == 0 { format!("{prefix}{hash}{suffix}") } else { format!("{prefix}{hash}-{n}{suffix}") };
            let (relative, target) = asset_file(self.root, directory, self.id, &name)?;
            if !target.try_exists()? { return Ok((relative, Some(target))); }
            if target.is_file() && hash_file(&mut std::fs::File::open(&target)?)? == hash { return Ok((relative, None)); }
            n += 1;
        }
    }
}

fn hash_file(file: &mut std::fs::File) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(file, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

/// Resolve portable resource paths, including Windows separators in older notes.
pub(crate) fn relative_asset_path(src: &str) -> Option<String> {
    if Path::new(src).is_absolute() { return None; }
    let path = super::resolve_path(if src.starts_with("../") || src.starts_with("..\\") { NOTES } else { "" }, src)?;
    let (directory, rest) = path.split_once('/')?;
    let directory = super::RESOURCE_DIRS.into_iter().find(|dir| directory.eq_ignore_ascii_case(dir))?;
    Some(format!("{directory}/{rest}"))
}

pub(crate) fn absolute_asset_suffix(src: &str) -> Option<String> {
    let src = src.strip_prefix("file://").unwrap_or(src).replace('\\', "/");
    if !src.starts_with('/') && src.as_bytes().get(1) != Some(&b':') { return None; }
    src.match_indices('/').rev().find_map(|(i, _)| relative_asset_path(&src[i + 1..]))
}

pub(crate) fn explicit_owner(path: &str) -> Option<&str> {
    let (_, rest) = path.split_once('/')?;
    let (owner, _) = rest.split_once('/')?;
    uuid::Uuid::parse_str(owner).is_ok().then_some(owner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn failed_normalization_rolls_back_only_new_files_and_preserves_edited_images() {
        let root = std::env::temp_dir().join(format!("otter-assets-{}", uuid::Uuid::new_v4()));
        let id = uuid::Uuid::new_v4().to_string();
        let other = uuid::Uuid::new_v4().to_string();
        let image = write_image(&root, &other, "preview.png", b"image").unwrap();
        let drawing = Store::save_drawing(&root, &other, b"original", 400, 200).unwrap();
        let existing = Store::save_drawing(&root, &id, b"keep", 400, 200).unwrap();
        fs::write(root.join("report.txt"), b"report").unwrap();
        let initial = format!(r#"<img path="{image}"/><img src="data:image/png;base64,iVBORw0KGgo="/>"#);
        let doc = crate::docxml::parse(&initial).unwrap();
        let saved = normalize_assets(&root, &id, &doc, false).unwrap();
        let paths = saved.asset_sources();
        let inline = paths.iter().find(|path| path.contains("/b64-")).unwrap();
        fs::write(root.join(inline), b"edited").unwrap();
        let xml = format!(r#"{initial}<drawing path="{}" preview="{image}"/><p><source path="report.txt" name="Report"/></p><img path="Images/{other}/missing.png"/>"#, drawing.source);
        let bad = crate::docxml::parse(&xml).unwrap();
        for _ in 0..2 {
            assert!(normalize_assets_at(&root, &id, &bad, false, Some(&root)).is_err());
            assert_eq!(fs::read_dir(root.join(DRAWING).join(&id)).unwrap().count(), 1);
            assert_eq!(fs::read(root.join(&existing.source)).unwrap(), b"keep");
            assert_eq!(fs::read_dir(root.join(IMAGE).join(&id)).unwrap().count(), 2);
            assert_eq!(fs::read(root.join(inline)).unwrap(), b"edited");
            assert!(!root.join(FILES).join(&id).exists());
        }
        write_image(&root, &other, "missing.png", b"now available").unwrap();
        let good = normalize_assets_at(&root, &id, &bad, false, Some(&root)).unwrap();
        let paths = good.asset_sources();
        assert!(paths.iter().all(|path| explicit_owner(path) == Some(id.as_str()) && root.join(path).is_file()));
        assert!(paths.iter().any(|path| path.starts_with("Files/")));
        assert!(paths.iter().any(|path| path.starts_with("Drawings/")));
        assert_eq!(fs::read(root.join(inline)).unwrap(), b"edited");
        assert_eq!(fs::read(root.join(paths.iter().find(|path| path.contains("/b64-")).unwrap())).unwrap(), b"\x89PNG\r\n\x1a\n");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn retrying_adoption_of_a_broken_note_leaves_no_copied_drawing() {
        let root = std::env::temp_dir().join(format!("otter-adopt-{}", uuid::Uuid::new_v4()));
        let mut store = Store::open_at(root.clone()).unwrap();
        let other = uuid::Uuid::new_v4().to_string();
        let source = Store::save_drawing(&root, &other, b"original", 400, 200).unwrap().source;
        let xml = format!(r#"<drawing path="{source}"/><img path="Images/{other}/missing.png"/>"#);
        fs::write(root.join("Notes/pending.xml"), &xml).unwrap();
        for _ in 0..2 {
            assert!(store.list().is_empty());
            assert_eq!(fs::read_dir(root.join(DRAWING)).unwrap().count(), 1);
            assert_eq!(fs::read(root.join(&source)).unwrap(), b"original");
            assert_eq!(fs::read_to_string(root.join("Notes/pending.xml")).unwrap(), xml);
        }
        fs::remove_dir_all(root).unwrap();
    }
}
