//! Import Markdown as documents and export or copy documents as CommonMark/GFM.

use crate::model::*;
use std::path::{Path, PathBuf};

/// 导出 Markdown 设置.
#[derive(Default)]
pub struct Options<'a> {
    pub library_root: Option<&'a std::path::Path>,
    /// Titles of the document's child pages (what 子页面列表 shows).
    pub sub_pages: &'a [String],
    /// 所有内容: images are kept, local ones copied into this folder next to
    /// the .md file. None is 仅文本（不含图片和附件）.
    pub assets: Option<&'a str>,

}

pub struct Export {
    pub missing: usize,
    pub text: String,
    /// Local image files to copy: (source, path relative to the .md file).
    pub files: Vec<(PathBuf, String)>,
    pub drawings: Vec<DrawingExport>,
}

/// A drawing's output paths, relative to the exported Markdown file.
pub struct DrawingExport {
    pub drawing: Drawing,
    pub png: String,
    pub source: Option<String>,
}

#[cfg(test)]
pub fn to_markdown(doc: &Document) -> String {
    export(doc, &Options { assets: Some("assets"), ..Default::default() }).text
}

pub fn export(doc: &Document, opts: &Options) -> Export {
    let mut w = Writer::new(opts);
    let mut out = String::new();
    let title = doc.title.text.trim();
    if !title.is_empty() {
        out.push_str(&format!("# {}\n\n", escape(title)));
    }
    out.push_str(&w.blocks(&doc.blocks));
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    out.push('\n');
    Export { text: out, files: w.files, drawings: w.drawings, missing: w.missing }
}

/// 复制为 Markdown (#60): `blocks` (and the title, for a whole document) as
/// Markdown text. Equations stay LaTeX; local images and attachments are
/// linked by their absolute paths, nothing is copied.
pub fn clipboard(title: Option<&str>, blocks: &[Block], library_root: &Path) -> String {
    let opts = Options { library_root: Some(library_root), ..Default::default() };
    let mut w = Writer::new(&opts);
    w.clipboard = true;
    let mut out = title.map(str::trim).filter(|t| !t.is_empty()).map(|t| format!("# {}\n\n", escape(t))).unwrap_or_default();
    out.push_str(&w.blocks(blocks));
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    out.push('\n');
    out
}

/// One top-level block as written, and the separator before it.
struct Piece {
    sep: &'static str,
    text: String,
}

struct Writer<'a> {
    missing: usize,
    clipboard: bool,
    opts: &'a Options<'a>,
    files: Vec<(PathBuf, String)>,
    asset_names: std::collections::HashSet<String>,
    drawings: Vec<DrawingExport>,
}

impl<'a> Writer<'a> {
    fn new(opts: &'a Options<'a>) -> Self { Self { opts, files: vec![], asset_names: Default::default(), drawings: vec![], missing: 0, clipboard: false } }

    /// Blocks separated by blank lines; consecutive list items stay tight.
    fn blocks(&mut self, bs: &[Block]) -> String {
        self.pieces(bs).into_iter().flat_map(|p| [p.sep.to_string(), p.text]).collect()
    }

    /// `blocks`, one piece per block written (empty ones are left out).
    fn pieces(&mut self, bs: &[Block]) -> Vec<Piece> {
        let mut out: Vec<Piece> = vec![];
        let mut prev_list = false;
        let mut prev: Option<&BlockKind> = None;
        let mut seq = 0u32;
        for b in bs.iter() {
            let list = b.kind.is_list();
            // Different kinds of list are separate lists.
            // An item numbered on its own starts a new list (read back, a tight one would continue the last).
            let same = prev.is_some_and(|p| std::mem::discriminant(p) == std::mem::discriminant(&b.kind)) && !matches!(b.kind, BlockKind::Ordered { seq: Some(_) });
            prev = Some(&b.kind);
            match &b.kind {
                BlockKind::Ordered { seq: Some(n) } => seq = *n,
                BlockKind::Ordered { seq: None } => seq = if prev_list && seq > 0 { seq + 1 } else { 1 },
                _ => seq = 0,
            }
            let s = self.block(b, seq);
            if s.is_empty() && !list {
                continue;
            }
            let sep = if out.is_empty() { "" } else if list && prev_list && same { "\n" } else { "\n\n" };
            out.push(Piece { sep, text: s });
            prev_list = list;
        }
        out
    }

    fn block(&mut self, b: &Block, seq: u32) -> String {
        let text = inline(&b.text, self);
        let nested = |w: &mut Self, head: String| -> String {
            if b.children.is_empty() {
                return head;
            }
            format!("{head}\n{}", indent(&w.blocks(&b.children), "    "))
        };
        match &b.kind {
            BlockKind::Text => nested(self, paragraph(text)),
            BlockKind::Heading { level, .. } => nested(self, format!("{} {text}", "#".repeat((*level).clamp(1, 6) as usize))),
            BlockKind::Bullet => nested(self, format!("- {text}")),
            BlockKind::Ordered { .. } => nested(self, format!("{seq}. {text}")),
            BlockKind::Todo { done } => nested(self, format!("- [{}] {text}", if *done { "x" } else { " " })),
            BlockKind::Code { lang, .. } => {
                let lang = if lang.eq_ignore_ascii_case("plain text") { String::new() } else { lang.to_lowercase().replace(' ', "") };
                let fence = ticks(&b.text.text, 3);
                format!("{fence}{lang}\n{}\n{fence}", b.text.text)
            }
            BlockKind::Quote => indent(&self.blocks(&b.children), "> "),
            BlockKind::Callout { emoji, .. } => {
                let body = self.blocks(&b.children);
                indent(&format!("{emoji} {body}"), "> ")
            }
            BlockKind::Divider => "---".into(),
            BlockKind::Drawing(d) => self.drawing(d),
            BlockKind::Image { src, caption, .. } if self.clipboard => {
                format!("![{}]({})", escape(caption.as_deref().unwrap_or_default()), link_target(&self.absolute_source(src)))
            }
            BlockKind::Image { src, caption, .. } => match self.opts.assets {
                Some(dir) => {
                    let alt = caption.clone().unwrap_or_default();
                    format!("![{}]({})", escape(&alt), export_target(&self.image(src, dir)))
                }
                None => String::new(),
            },
            BlockKind::Table(t) => table(t, self),
            BlockKind::Grid | BlockKind::Column { .. } => self.blocks(&b.children),
            // An add-on block: Markdown has nothing for it.
            BlockKind::Countdown(_) => String::new(),
            BlockKind::File(f) => self.file_link(f).map(|url| format!("[{}]({url})", escape(&f.name))).unwrap_or_else(|| escape(&f.name)),
            BlockKind::SubPageList => {
                self.opts.sub_pages.iter().map(|t| format!("- {}", escape(&crate::model::display_title(t)))).collect::<Vec<_>>().join("\n")
            }
            BlockKind::Raw { xml, .. } => match crate::docxml::raw_summary(xml) {
                (text, Some(link)) if crate::paste::link_ok(&link) => format!("[{}]({})", escape(if text.is_empty() { &link } else { &text }), link.replace(' ', "%20")),
                (text, _) => escape(&text).replace('\n', "<br>"),
            },
        }
    }

    fn file_link(&mut self, file: &FileBlock) -> Option<String> {
        if self.clipboard {
            return (!file.src.is_empty()).then(|| asset_link_target(&self.absolute_source(&file.src)));
        }
        let dir = self.opts.assets.filter(|_| file.src_kind == "path")?;
        let link = self.image(&file.src, dir);
        (!link.is_empty()).then(|| export_target(&link))
    }

    fn text_link(&mut self, link: &str) -> Option<String> {
        if crate::paste::link_ok(link) { return Some(link.to_string()); }
        // A missing import has no managed file. Keep the original destination
        // so the user can put the asset back beside the exported Markdown.
        if exported_attachment(link).is_some() {
            if !self.clipboard && self.opts.assets.is_some() { self.missing += 1; }
            return Some(link.to_string());
        }
        crate::store::markdown_asset_dir(link)?;
        let target = link.split(['#', '?']).next().unwrap_or_default();
        let path = percent_decode(target);
        let path = crate::store::relative_asset_path(&path).unwrap_or(path);
        let stored = if self.clipboard { self.absolute_source(&path) } else { self.image(&path, self.opts.assets?) };
        if stored.is_empty() { return Some(link.to_string()); }
        Some(format!("{}{}", asset_link_target(&stored), &link[target.len()..]))
    }

    fn drawing(&mut self, d: &Drawing) -> String {
        if self.clipboard && !d.source.is_empty() {
            return format!("![Excalidraw {}x{}]({})", d.width, d.height, link_target(&self.absolute_source(&d.source)));
        }
        let (preview, source) = if self.clipboard {
            ((!d.preview.is_empty()).then(|| self.absolute_source(&d.preview)), None)
        } else if let Some(dir) = self.opts.assets && (!d.source.is_empty() || !d.preview.is_empty()) {
            let plan = if let Some(n) = self.drawings.iter().position(|p| p.drawing.source == d.source && p.drawing.preview == d.preview) {
                &self.drawings[n]
            } else {
                let src = if d.source.is_empty() { &d.preview } else { &d.source };
                let name = src.strip_prefix("git-lfs:").and_then(|s| s.split_once(':')).map_or(src.as_str(), |(oid, _)| oid);
                let stem = Path::new(name).file_stem().and_then(|s| s.to_str()).unwrap_or("drawing");
                let png = self.asset_name(dir, stem, ".png");
                let source = (!d.source.is_empty()).then(|| self.asset_name(dir, stem, ".excalidraw"));
                self.drawings.push(DrawingExport { drawing: d.clone(), png, source });
                self.drawings.last().unwrap()
            };
            (Some(plan.png.clone()), plan.source.clone())
        } else { return String::new() };
        let image = preview.map_or_else(String::new, |url| format!("![Excalidraw]({})", export_target(&url)));
        match source { Some(url) => format!("{image} [Excalidraw]({})", asset_link_target(&url)).trim_start().to_string(), None => image }
    }

    /// Resolve a local resource for Copy as Markdown.
    fn absolute_source(&self, src: &str) -> String {
        if src.contains("://") && !src.starts_with("file://") || src.starts_with("data:") {
            return src.to_string();
        }
        let raw = Path::new(src.strip_prefix("file://").unwrap_or(src));
        let root = self.opts.library_root.map(Path::to_path_buf).unwrap_or_else(crate::store::Store::root_dir);
        // Relative sources left after `parse_file` belong to the library.
        let abs = if raw.is_absolute() || raw.components().next().and_then(|p| p.as_os_str().to_str())
            .is_some_and(|p| crate::store::RESOURCE_DIRS.contains(&p)) {
            crate::store::image_path_in(&root, src).unwrap_or_else(|| root.join(raw))
        } else { root.join(raw) };
        abs.to_string_lossy().into_owned()
    }

    /// The link for an image: remote ones stay remote, local files get a
    /// copy in the assets folder (same name, numbered on clashes). An inline
    /// base64 image that couldn't be written out (too big, not a picture)
    /// stays inline, so saving never drops it (#133).
    fn image(&mut self, src: &str, dir: &str) -> String {
        if src.starts_with("http://") || src.starts_with("https://") || src.starts_with("data:image/") {
            return src.to_string();
        }
        let Some(path) = crate::store::export_path_in(self.opts.library_root.unwrap_or(&crate::store::Store::root_dir()), src) else { self.missing += 1; return String::new() };
        if let Some((_, rel)) = self.files.iter().find(|(p, _)| *p == path) {
            return rel.clone();
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("image").to_string();
        let ext = path.extension().and_then(|s| s.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
        let rel = self.asset_name(dir, &stem, &ext);
        self.files.push((path, rel.clone()));
        rel
    }

    fn asset_name(&mut self, dir: &str, stem: &str, ext: &str) -> String {
        for n in 1.. {
            let rel = if n == 1 { format!("{dir}/{stem}{ext}") } else { format!("{dir}/{stem}-{n}{ext}") };
            // Export bundles must also work on case-insensitive volumes.
            if self.asset_names.insert(rel.to_lowercase()) { return rel }
        }
        unreachable!()
    }
}

/// The portable, two-component destination written by a full Markdown export.
pub fn exported_attachment(link: &str) -> Option<String> {
    let target = link.split(['#', '?']).next()?;
    let (dir, name) = target.split_once('/')?;
    let (dir, name) = (percent_decode(dir), percent_decode(name));
    if !dir.ends_with(".assets") || dir == ".assets" || matches!(name.as_str(), "" | "." | "..")
        || [dir.as_str(), &name].iter().any(|part| part.contains(['/', '\\', ':'])) { return None; }
    Some(format!("{dir}/{name}"))
}

fn export_target(link: &str) -> String {
    if link.contains("://") || link.starts_with("data:") { link_target(link) } else { asset_link_target(link) }
}

/// The preview and editable source written together by drawing().
pub(crate) fn exported_drawing(line: &str) -> Option<&str> {
    let (png, source) = line.strip_prefix("![Excalidraw](")?.strip_suffix(')')?.split_once(") [Excalidraw](")?;
    let preview = exported_attachment(png)?;
    let drawing = exported_attachment(source)?;
    (preview.ends_with(".png") && drawing.ends_with(".excalidraw")
        && Path::new(&preview).parent() == Path::new(&drawing).parent()).then_some(source)
}

/// A link target that survives the parser: spaces and parentheses escaped.
pub(crate) fn link_target(s: &str) -> String {
    s.replace(' ', "%20").replace('(', "%28").replace(')', "%29")
}

pub(crate) fn asset_link_target(s: &str) -> String {
    link_target(&s.replace('%', "%25").replace('#', "%23").replace('?', "%3F"))
}

/// Splits off a leading YAML front matter block (`---` … `---`), kept
/// verbatim and written back unchanged.
pub fn front_matter(text: &str) -> (&str, &str) {
    let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) else { return ("", text) };
    let mut at = text.len() - rest.len();
    for line in rest.split_inclusive('\n') {
        at += line.len();
        if line.trim_end() == "---" {
            let tail = &text[at..];
            let blank = tail.len() - tail.trim_start_matches(['\n', '\r']).len();
            return (&text[..at + blank], &text[at + blank..]);
        }
    }
    ("", text)
}

pub fn is_excalidraw_path(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("excalidraw"))
        || path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.to_ascii_lowercase().ends_with(".excalidraw.md"))
}

pub fn is_obsidian_drawing(text: &str) -> bool {
    front_matter(text.trim_start_matches('\u{feff}')).0.lines()
        .any(|line| line.split_once(':').is_some_and(|(key, _)| key.trim_end() == "excalidraw-plugin"))
}

/// Probe only the leading front matter when deciding whether to open a file as a note.
pub fn is_drawing_file(path: &Path) -> bool {
    use std::io::Read;
    if is_excalidraw_path(path) { return true }
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("md")) || !path.is_file() { return false }
    let Ok(file) = std::fs::File::open(path) else { return false };
    let mut head = Vec::new();
    let _ = file.take(8192).read_to_end(&mut head);
    is_obsidian_drawing(&String::from_utf8_lossy(&head))
}

/// `%20` and friends in a link.
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len()
            && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

/// Relative and `file://` image sources made absolute against `base`.
pub fn resolve_images(blocks: &mut [Block], base: &Path) {
    for b in blocks.iter_mut() {
        resolve_images(&mut b.children, base);
        if let BlockKind::Table(t) = &mut b.kind {
            for cell in t.rows.iter_mut().flatten() {
                resolve_images(&mut cell.blocks, base);
            }
        }
        let BlockKind::Image { src, .. } = &mut b.kind else { continue };
        if src.contains("://") && !src.starts_with("file://") || src.starts_with("data:") {
            continue;
        }
        let path = match src.strip_prefix("file://") {
            Some(p) => PathBuf::from(percent_decode(p)),
            None => base.join(percent_decode(src)),
        };
        *src = path.to_string_lossy().to_string();
    }
}

/// The picture formats the editor shows (`src/editor/image.rs`).
const PICTURES: [&str; 6] = ["jpeg", "jpg", "png", "gif", "webp", "bmp"];

/// On import: a paragraph that is just `![[name.png]]` (or `![[name.png|300]]`)
/// — how Obsidian and its exports embed a picture — as that picture. Looked up
/// the way Obsidian does: beside the page, in the vault's attachment folder,
/// at the vault's top, then anywhere in the vault by a name only one file has.
/// The vault is the nearest folder above the page holding `.obsidian`, else
/// `root` (the folder being imported). What can't be found or shown
/// (`![[page#heading]]`, a missing file, an svg) stays the text it was.
pub fn wiki_images(blocks: &mut [Block], page_dir: &Path, root: Option<&Path>) {
    wiki_assets(blocks, page_dir, root, |_| None);
}

pub fn wiki_assets(blocks: &mut [Block], page_dir: &Path, root: Option<&Path>, mut drawing: impl FnMut(&Path) -> Option<Drawing>) {
    let vault = page_dir.ancestors().find(|d| d.join(".obsidian").is_dir()).or(root);
    let attachments = vault.and_then(|v| {
        let app: serde_json::Value = serde_json::from_slice(&std::fs::read(v.join(".obsidian/app.json")).ok()?).ok()?;
        let f = app.get("attachmentFolderPath")?.as_str()?.trim_end_matches('/');
        Some(match f.strip_prefix("./") { Some(r) => page_dir.join(r), None if f == "." => page_dir.to_path_buf(), None => v.join(f.trim_start_matches('/')) })
    });
    let mut by_name: Option<std::sync::Arc<Names>> = None;
    let mut find = |name: &str| {
        let p = Path::new(name);
        let found = [Some(page_dir), attachments.as_deref(), vault].into_iter().flatten().map(|d| d.join(p)).find(|p| p.is_file());
        found.or_else(|| {
            let v = vault?;
            let names = by_name.get_or_insert_with(|| vault_names(v));
            let names: &Names = names;
            match names.get(&p.file_name()?.to_string_lossy().to_lowercase())?.as_slice() { [one] => Some(one.clone()), _ => None }
        })
    };
    wiki_embeds(blocks, &mut |name, width| {
        let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
        if PICTURES.contains(&ext.as_str()) {
            let path = find(name)?;
            return Some(BlockKind::Image { src_kind: "src".into(), src: path.to_string_lossy().into_owned(), width, height: None, caption: None, crop: None });
        }
        let path = find(name).or_else(|| find(&format!("{name}.md")))?;
        if !is_drawing_file(&path) { return None }
        let mut drawing = drawing(&path)?;
        if let Some(width) = width {
            let w = (width.clamp(16., 640.) * 2.) as u32;
            drawing.height = (w as f32 * drawing.height as f32 / drawing.width as f32).round().clamp(1., 8192.) as u32;
            drawing.width = w;
        }
        Some(BlockKind::Drawing(drawing))
    });
}

pub(crate) fn wiki_embeds(blocks: &mut [Block], resolve: &mut dyn FnMut(&str, Option<f32>) -> Option<BlockKind>) {
    for b in blocks.iter_mut() {
        wiki_embeds(&mut b.children, resolve);
        if let BlockKind::Table(t) = &mut b.kind {
            for cell in t.rows.iter_mut().flatten() { wiki_embeds(&mut cell.blocks, resolve); }
        }
        if !matches!(b.kind, BlockKind::Text) { continue; }
        let Some(inner) = b.text.text.trim().strip_prefix("![[").and_then(|r| r.strip_suffix("]]")) else { continue };
        let (name, size) = inner.split_once('|').map_or((inner, None), |(n, s)| (n, Some(s)));
        // `![[page#heading]]` embeds part of a page, not a file.
        let name = name.trim();
        if name.is_empty() || name.contains(['#', '^']) || name.contains("]]") { continue; }
        // `|300` or `|300x200`: the width.
        let width = size.and_then(|s| s.trim().split('x').next()?.trim().parse::<f32>().ok()).filter(|w| *w > 0.);
        if let Some(kind) = resolve(name, width) {
            b.kind = kind;
            b.text = RichText::default();
        }
    }
}

pub(crate) fn drawing_embeds(blocks: &mut [Block]) {
    for b in blocks {
        drawing_embeds(&mut b.children);
        if let BlockKind::Table(t) = &mut b.kind {
            for cell in t.rows.iter_mut().flatten() { drawing_embeds(&mut cell.blocks); }
        }
        let BlockKind::Image { src, caption, .. } = &b.kind else { continue };
        let dimensions = caption.as_deref().and_then(|alt| alt.strip_prefix("Excalidraw ")).and_then(|size| size.split_once('x'))
            .and_then(|(w, h)| Some((w.parse::<u32>().ok()?.clamp(1, 8192), h.parse::<u32>().ok()?.clamp(1, 8192))));
        let path = Path::new(src);
        if src.contains("://") || !(is_excalidraw_path(path)
            || dimensions.is_some() && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("md"))) { continue; }
        let (width, height) = dimensions.unwrap_or((960, 540));
        b.kind = BlockKind::Drawing(Drawing { source: src.clone(), preview: String::new(), width, height });
    }
}

type Names = std::collections::HashMap<String, Vec<PathBuf>>;

/// Every file in `vault` by lower-case name (folders starting with `.` skipped;
/// at most 50 000 entries). Kept a minute: a folder import asks once per page.
fn vault_names(vault: &Path) -> std::sync::Arc<Names> {
    static LAST: std::sync::Mutex<Option<(PathBuf, std::time::Instant, std::sync::Arc<Names>)>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((v, t, n)) = &*last && v == vault && t.elapsed().as_secs() < 60 { return n.clone(); }
    let n = std::sync::Arc::new(walk_names(vault));
    *last = Some((vault.to_path_buf(), std::time::Instant::now(), n.clone()));
    n
}

fn walk_names(vault: &Path) -> Names {
    let (mut out, mut stack, mut seen) = (Names::new(), vec![vault.to_path_buf()], 0);
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 50_000 { return out; }
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') { continue; }
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(t) if t.is_file() => out.entry(name.to_lowercase()).or_default().push(e.path()),
                _ => {}
            }
        }
    }
    out
}

/// A Markdown file as a page: `title` is its name (a Markdown file has no
/// title of its own), the body every line after the front matter. `base`:
/// the folder of a file outside the library, which relative images resolve
/// against.
pub fn parse_file(text: &str, title: &str, base: Option<&Path>) -> Document {
    let text = text.trim_start_matches('\u{feff}');
    let (_, body) = front_matter(text);
    let mut blocks = crate::paste::markdown_to_blocks(body, crate::paste::Off { file: true, alt: true, ..Default::default() });
    if let Some(dir) = base {
        resolve_images(&mut blocks, dir);
    }
    drawing_embeds(&mut blocks);
    if blocks.is_empty() {
        blocks.push(Block::text(""));
    }
    Document { title: RichText::plain(title), icon: None, cover: None, blocks }
}

fn table(t: &Table, writer: &mut Writer<'_>) -> String {
    let cols = t.rows.iter().map(|r| r.len()).max().unwrap_or(0).max(1);
    let mut cell = |c: &TableCell| {
        let parts: Vec<String> = writer.pieces(&c.blocks).into_iter().map(|p| p.text.replace('\n', "<br>")).collect();
        parts.join("<br>").replace('|', "\\|")
    };
    let mut row = |r: &Vec<TableCell>| {
        let mut cells: Vec<String> = r.iter().map(&mut cell).collect();
        cells.resize(cols, String::new());
        format!("| {} |", cells.join(" | "))
    };
    // A column's alignment is its cells' most common one (ties go to the
    // header's), so a row added since keeps the column as it was.
    let sep = |c: usize| {
        let of = |r: &Vec<TableCell>| r.get(c).and_then(|x| x.blocks.first()).map(|b| b.align);
        let n = |a| t.rows.iter().filter(|r| of(r) == Some(a)).count();
        let head = t.rows.first().and_then(of).unwrap_or_default();
        let a = [Align::Left, Align::Center, Align::Right].into_iter().fold(head, |best, a| if n(a) > n(best) { a } else { best });
        match a {
            Align::Left => " --- |",
            Align::Center => " :---: |",
            Align::Right => " ---: |",
        }
    };
    let mut lines = vec![];
    let mut rows = t.rows.iter();
    match rows.next() {
        Some(r) => lines.push(row(r)),
        None => lines.push(row(&vec![])),
    }
    lines.push(format!("|{}", (0..cols).map(sep).collect::<String>()));
    lines.extend(rows.map(row));
    lines.join("\n")
}

fn indent(s: &str, prefix: &str) -> String {
    s.lines()
        .map(|l| if l.is_empty() && prefix.trim().is_empty() { String::new() } else { format!("{prefix}{l}").trim_end().to_string() })
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '~') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn ticks(s: &str, min: usize) -> String {
    let longest = s.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(min.max(longest + 1))
}

fn paragraph(mut text: String) -> String {
    let start = text.len() - text.trim_start_matches(' ').len();
    let s = &text[start..];
    let at = if s.starts_with(['#', '>', '-', '+', '=']) { Some(start) }
        else {
            let n = s.bytes().take_while(u8::is_ascii_digit).count();
            (n > 0 && n <= 9 && s[n..].starts_with(['.', ')']) && s[n + 1..].starts_with([' ', '\t'])).then_some(start + n)
        };
    if let Some(at) = at { text.insert(at, '\\'); }
    text
}

#[derive(PartialEq, Clone, Default)]
struct Md {
    bold: bool,
    italic: bool,
    strike: bool,
    underline: bool,
    code: bool,
    link: Option<String>,
    /// An equation: its own run, written as it is (escaping would change the LaTeX).
    math: bool,
}

fn write_soft_breaks(out: &mut String, text: &str) {
    for part in text.split_inclusive('\n') {
        if let Some(line) = part.strip_suffix('\n') {
            out.push_str(line);
            out.push_str("<br>");
        } else { out.push_str(part); }
    }
}

fn inline(t: &RichText, writer: &mut Writer<'_>) -> String {
    // Merge runs that only differ in marks Markdown can't express (colors).
    let mut runs: Vec<(Md, String)> = vec![];
    for (r, m) in t.spans() {
        let s = match m.inline.as_ref().and_then(Inline::equation) {
            Some(src) if src.contains('\n') => t.text[r].chars().map(|_| format!("$$\n{src}\n$$")).collect(),
            Some(src) => t.text[r].chars().map(|_| format!("${src}$")).collect(),
            None => match &m.inline {
                Some(Inline { kind: InlineKind::File(f), .. }) => t.text[r].chars().map(|_| f.name.clone()).collect(),
                Some(obj) => {
                    // An 打开超链接 button exports as a link.
                    let (text, link) = crate::docxml::raw_summary(&obj.xml);
                    let s = match link.filter(|l| matches!(obj.kind, InlineKind::Button(_)) && crate::paste::link_ok(l)) {
                        Some(l) => format!("[{text}]({l})"),
                        None => text,
                    };
                    t.text[r].chars().map(|_| s.clone()).collect()
                }
                None => t.text[r].to_string(),
            },
        };
        let file_link = m.inline.as_ref().and_then(|obj| match &obj.kind { InlineKind::File(f) => writer.file_link(f), _ => None });
        let md = Md {
            bold: m.bold,
            italic: m.italic,
            strike: m.strike,
            underline: m.underline,
            code: m.code,
            link: file_link.or_else(|| m.link.as_deref().and_then(|link| writer.text_link(link))),
            math: m.inline.as_ref().and_then(Inline::equation).is_some(),
        };
        match runs.last_mut() {
            Some((last, text)) if *last == md && !md.math => text.push_str(&s),
            _ => runs.push((md, s)),
        }
    }
    let mut out = String::new();
    for (m, s) in runs {
        if s.is_empty() {
            continue;
        }
        // Emphasis markers must hug the text: keep outer spaces outside.
        let body = s.trim();
        let lead = &s[..s.len() - s.trim_start().len()];
        let trail = &s[s.trim_end().len()..];
        if m.math {
            out.push_str(&s);
            continue;
        }
        if body.is_empty() {
            write_soft_breaks(&mut out, &s);
            continue;
        }
        let mut x = if m.code {
            body.split('\n').map(|line| {
                if line.is_empty() { return String::new(); }
                let tick = ticks(line, 1);
                let pad = if line.starts_with('`') || line.ends_with('`') || line.starts_with(' ') || line.ends_with(' ') { " " } else { "" };
                format!("{tick}{pad}{line}{pad}{tick}")
            }).collect::<Vec<_>>().join("\n")
        } else {
            escape(body)
        };
        if m.underline {
            x = format!("<u>{x}</u>");
        }
        if m.strike {
            x = format!("~~{x}~~");
        }
        if m.italic {
            x = format!("*{x}*");
        }
        if m.bold {
            x = format!("**{x}**");
        }
        if let Some(url) = &m.link {
            x = format!("[{x}]({})", url.replace(' ', "%20").replace(')', "%29"));
        }
        write_soft_breaks(&mut out, lead);
        write_soft_breaks(&mut out, &x);
        write_soft_breaks(&mut out, trail);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_images_and_editable_drawings_survive_escaped_asset_paths() {
        let root = std::env::temp_dir().join(format!("otter-export-{}", uuid::Uuid::new_v4()));
        let doc = crate::docxml::parse(r#"<title>T</title><img path="Images/pic.png"/><drawing path="Drawings/d.excalidraw"/>"#).unwrap();
        std::fs::create_dir_all(root.join("Images")).unwrap();
        std::fs::write(root.join("Images/pic.png"), b"image").unwrap();
        let dir = "Doc (1) #20%.assets";
        let out = export(&doc, &Options { assets: Some(dir), library_root: Some(&root), ..Default::default() });
        let parsed = parse_file(&out.text, "T", Some(&root));
        assert!(parsed.blocks.iter().any(|b| matches!(&b.kind, BlockKind::Image { src, .. } if Path::new(src) == root.join(dir).join("pic.png"))));
        assert!(parsed.blocks.iter().any(|b| matches!(&b.kind, BlockKind::Drawing(d) if Path::new(&d.source) == root.join(dir).join("d.excalidraw"))));
        assert!(exported_drawing("![Excalidraw](a.assets/a.png) [Excalidraw](b.assets/b.excalidraw)").is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn table_export_keeps_nested_blocks_and_distinct_assets() {
        let root = std::env::temp_dir().join(format!("otter-export-{}", uuid::Uuid::new_v4()));
        let doc = crate::docxml::parse(r#"<title>T</title><table><tbody><tr><td>
            <p>a<p>in|ner</p></p><blockquote><p>quote</p></blockquote><img path="Images/x/p.png"/>
            <figure><source path="Files/x/a/Draft.txt" name="Draft.txt"/></figure>
            <figure><source path="Files/x/b/draft.txt" name="draft.txt"/></figure>
            <drawing path="Drawings/x/d.excalidraw"/></td></tr></tbody></table>"#).unwrap();
        for rel in doc.asset_sources() {
            let path = root.join(&rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, rel.as_bytes()).unwrap();
        }
        let out = export(&doc, &Options { assets: Some("T.assets"), library_root: Some(&root), ..Default::default() });
        assert!(out.text.contains("in\\|ner") && out.text.contains("quote") && out.text.contains("<br>"), "{}", out.text);
        assert_eq!((out.files.len(), out.drawings.len(), out.missing), (3, 1, 0));
        std::fs::create_dir(root.join("T.assets")).unwrap();
        for (src, rel) in &out.files {
            assert!(out.text.contains(rel));
            std::fs::copy(src, root.join(rel)).unwrap();
        }
        assert!(out.text.contains("T.assets/draft-2.txt"));
        for (src, rel) in &out.files { assert_eq!(std::fs::read(src).unwrap(), std::fs::read(root.join(rel)).unwrap()); }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inline_attachments_export_links_and_copies_including_tables() {
        let root = std::env::temp_dir().join(format!("otter-export-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("Files")).unwrap();
        std::fs::write(root.join("Files/report #(1)%.pdf"), b"pdf").unwrap();
        let file = FileBlock { src_kind: "path".into(), src: "Files/report #(1)%.pdf".into(), name: "Report [1]".into(), view: FileView::Card };
        let mut text = RichText::plain("before ");
        text.push("\u{fffc}", Marks { inline: Some(crate::docxml::to_inline(InlineKind::File(file))), ..Default::default() });
        text.push(" after", Marks::default());
        let mut table = Table { col_widths: vec![], header_rows: 0, header_col: false, rows: vec![vec![TableCell::empty()]] };
        table.rows[0][0].blocks = vec![Block::new(BlockKind::Text, text.clone())];
        let doc = Document { blocks: vec![Block::new(BlockKind::Text, text), Block::new(BlockKind::Table(table), RichText::default())], ..Default::default() };
        let out = export(&doc, &Options { assets: Some("out.assets"), library_root: Some(&root), ..Default::default() });
        assert_eq!(out.files.len(), 1);
        assert_eq!(out.missing, 0);
        assert_eq!(out.text.matches("[Report \\[1\\]](out.assets/report%20%23%281%29%25.pdf)").count(), 2);
        let plain = export(&doc, &Options { library_root: Some(&root), ..Default::default() });
        assert!(plain.files.is_empty());
        assert!(!plain.text.contains("out.assets"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inline_equations_are_not_escaped() {
        let text = "a $X_t + \\alpha*b*$ z\n";
        let mut out = text.to_string();
        for _ in 0..3 { out = to_markdown(&parse_file(&out, "", None)); }
        assert_eq!(out, text);
    }

    #[test]
    fn clipboard_keeps_structure_equations_and_local_paths() {
        let root = std::env::temp_dir().join("otter-clip-root");
        let mut eq = RichText::plain("e: ");
        eq.push("\u{fffc}", Marks { inline: Some(crate::docxml::to_inline(InlineKind::Equation("X_t".into()))), ..Default::default() });
        let blocks = vec![
            Block::new(BlockKind::Heading { level: 2, seq_auto: false }, RichText::plain("小节")),
            Block::new(BlockKind::Todo { done: true }, RichText::plain("done")),
            Block::new(BlockKind::Text, eq),
            Block::new(BlockKind::Image { src_kind: "path".into(), src: "Images/a b.png".into(), width: None, height: None, caption: None, crop: None }, RichText::default()),
        ];
        let md = clipboard(Some("T"), &blocks, &root);
        let img = root.join("Images/a b.png").to_string_lossy().replace(' ', "%20");
        assert!(md.starts_with("# T\n\n## 小节\n\n- [x] done\n\ne: $X_t$\n\n![]("), "{md}");
        assert!(md.contains(&img), "{md}");
        assert!(!clipboard(None, &blocks[..1], &root).contains("# T"));
    }

    #[test]
    fn exports_common_blocks() {
        let mut bold = RichText::plain("a ");
        bold.push("bold ", Marks { bold: true, ..Default::default() });
        bold.push("link", Marks { link: Some("https://x.y".into()), ..Default::default() });
        let doc = Document {
            title: RichText::plain("标题"),
            blocks: vec![
                Block::new(BlockKind::Heading { level: 2, seq_auto: false }, RichText::plain("小节")),
                Block::new(BlockKind::Text, bold),
                Block::new(BlockKind::Ordered { seq: None }, RichText::plain("one"))
                    .with_children(vec![Block::new(BlockKind::Bullet, RichText::plain("sub"))]),
                Block::new(BlockKind::Ordered { seq: None }, RichText::plain("two")),
                Block::new(BlockKind::Todo { done: true }, RichText::plain("done")),
                Block::new(BlockKind::Code { lang: "Rust".into(), caption: None, wrap: false }, RichText::plain("fn main() {}")),
                Block::new(BlockKind::Quote, RichText::default()).with_children(vec![Block::text("q")]),
                Block::new(BlockKind::Divider, RichText::default()),
            ],
            ..Default::default()
        };
        let md = to_markdown(&doc);
        assert_eq!(
            md,
            "# 标题\n\n## 小节\n\na **bold** [link](https://x.y)\n\n1. one\n    - sub\n2. two\n\n- [x] done\n\n```rust\nfn main() {}\n```\n\n> q\n\n---\n"
        );
    }

    #[test]
    fn import_strips_front_matter_and_resolves_relative_images() {
        let src = "---\ntitle: x\n---\n\n# Heading\n\n![alt](img/a%20b.png)\n";
        let base = Path::new(if cfg!(windows) { "C:/notes" } else { "/notes" });
        let doc = parse_file(src, "page", Some(base));
        assert_eq!(doc.title.text, "page");
        assert_eq!(doc.blocks.len(), 2);
        assert!(matches!(&doc.blocks[1].kind, BlockKind::Image { src, .. } if Path::new(src) == base.join("img/a b.png")));
    }

    #[test]
    fn soft_breaks_round_trip_without_interpreting_literal_tags_or_code() {
        let mut code = RichText::default();
        code.push("code<br>sample\nsecond", Marks { code: true, ..Default::default() });
        let doc = Document { blocks: vec![
            Block::text("before\nafter\n\nlast literal <br>"),
            Block::new(BlockKind::Text, code),
        ], ..Default::default() };
        let contents = to_markdown(&doc);
        let reopened = parse_file(&contents, "", None);
        assert_eq!(reopened.blocks.len(), doc.blocks.len(), "{contents}");
        for (original, reopened) in doc.blocks.iter().zip(&reopened.blocks) {
            assert_eq!(original.text.text, reopened.text.text, "{contents}");
        }
        assert!(reopened.blocks[1].text.marks_at(2).code);
        assert_eq!(parse_file("existing<br>break\n", "", None).blocks[0].text.text, "existing\nbreak");
    }

    #[test]
    fn imports_display_math_after_front_matter() {
        let doc = parse_file("---\ntitle: x\n---\n\n$$\nV = I R\n$$\n", "page", None);
        assert!(doc.blocks.iter().any(|block| block.text.runs.iter().any(|run|
            run.marks.inline.as_ref().and_then(Inline::equation) == Some("V = I R"))));
    }

    #[test]
    fn display_math_export_keeps_surrounding_text() {
        let mut text = RichText::plain("before ");
        text.push(crate::editor::core::EQUATION, Marks { inline: Some(crate::docxml::to_inline(InlineKind::Equation("V = I R\nQ = I^2".into()))), ..Default::default() });
        text.push(" after", Marks::default());
        let doc = Document { blocks: vec![Block::new(BlockKind::Text, text)], ..Default::default() };
        assert_eq!(to_markdown(&doc), "before $$\nV = I R\nQ = I^2\n$$ after\n");
    }

    #[test]
    fn code_delimiters_outgrow_their_contents() {
        for text in ["before\n````\nafter", "a``b", "`first", "last`", "``````"] {
            for code in [true, false] {
                if !code && text.contains('\n') { continue; }
                let block = if code {
                    Block::new(BlockKind::Code { lang: "plaintext".into(), caption: None, wrap: false }, RichText::plain(text))
                } else {
                    let mut rich = RichText::default();
                    rich.push(text, Marks { code: true, ..Default::default() });
                    Block::new(BlockKind::Text, rich)
                };
                let doc = Document { blocks: vec![block], ..Default::default() };
                let out = to_markdown(&doc);
                let after = parse_file(&out, "", None);
                assert_eq!(after.blocks[0].text.text, text, "{out}");
                assert_eq!(after.blocks.len(), 1, "{out}");
                if !code { assert!(after.blocks[0].text.spans().all(|(_, m)| m.code), "{out}"); }
            }
        }
    }

    #[test]
    fn exports_literal_paragraph_prefixes_as_text() {
        for text in ["# heading", "1. numbered", "2) numbered", "> quote", "- bullet", "+ bullet", "---", "==="] {
            let doc = Document { blocks: vec![Block::text(text)], ..Default::default() };
            let out = to_markdown(&doc);
            let after = parse_file(&out, "", None);
            assert_eq!(after.blocks.len(), 1, "{out}");
            assert_eq!(after.blocks[0].kind, BlockKind::Text, "{out}");
            assert_eq!(after.blocks[0].text.text, text, "{out}");
        }
    }

    #[test]
    fn front_matter_needs_a_closing_line() {
        assert_eq!(front_matter("---\na: 1\n---\n\nbody"), ("---\na: 1\n---\n\n", "body"));
        assert_eq!(front_matter("---\nno end"), ("", "---\nno end"));
        assert_eq!(front_matter("body"), ("", "body"));
    }

    #[test]
    fn exports_tables() {
        let cell = |s: &str| TableCell { blocks: vec![Block::text(s)], ..TableCell::empty() };
        let t = Table { col_widths: vec![], header_rows: 1, header_col: false, rows: vec![vec![cell("a"), cell("b|c")], vec![cell("1")]] };
        assert_eq!(table(&t, &mut Writer::new(&Options::default())), "| a | b\\|c |\n| --- | --- |\n| 1 |  |");
        // Column alignment reads back from the delimiter row.
        let src = "| a | b | c |\n| :--- | :---: | ---: |\n| 1 | 2 | 3 |";
        let doc = parse_file(src, "", None);
        assert_eq!(to_markdown(&doc).trim_end(), "| a | b | c |\n| --- | :---: | ---: |\n| 1 | 2 | 3 |");
    }

    /// `![[a.png]]`, as Obsidian and its exports write it: beside the page,
    /// in the vault's attachment folder, or by a name only one file has.
    #[test]
    fn wiki_embeds_become_pictures_when_the_file_is_there() {
        let root = std::env::temp_dir().join(format!("otter-embed-{}", uuid::Uuid::new_v4()));
        let notes = root.join("notes");
        for d in ["notes", ".obsidian", "files", "deep/er"] { std::fs::create_dir_all(root.join(d)).unwrap(); }
        std::fs::write(root.join(".obsidian/app.json"), r#"{"attachmentFolderPath":"files"}"#).unwrap();
        for f in ["notes/p 1.png", "files/att.png", "deep/er/far.png", "drawing.svg", "notes/twice.png", "files/twice.png"] { std::fs::write(root.join(f), b"png").unwrap(); }
        let src = "4、\n\n![[p 1.png]]\n\n![[p 1.png|300x200]]\n\n![[att.png]]\n\n![[far.png]]\n\n![[missing.png]]\n\n![[page#heading]]\n\n![[drawing.svg]]\n\n![[deep/er/far.png]]\n";
        let mut doc = parse_file(src, "page", Some(&notes));
        wiki_images(&mut doc.blocks, &notes, None);
        let pics: Vec<(PathBuf, Option<f32>)> = doc.blocks.iter().filter_map(|b| match &b.kind {
            BlockKind::Image { src, width, .. } => Some((PathBuf::from(src), *width)),
            _ => None,
        }).collect();
        let p1 = notes.join("p 1.png");
        assert_eq!(pics, vec![(p1.clone(), None), (p1, Some(300.)), (root.join("files/att.png"), None), (root.join("deep/er/far.png"), None), (root.join("deep/er/far.png"), None)]);
        let texts: Vec<&str> = doc.blocks.iter().map(|b| b.text.text.as_str()).filter(|t| !t.is_empty()).collect();
        assert_eq!(texts, vec!["4、", "![[missing.png]]", "![[page#heading]]", "![[drawing.svg]]"]);
        // Imported as a DocxXML page (not edited as Markdown) too.
        let mut blocks = crate::paste::markdown_to_blocks("![[att.png]]\n", crate::paste::Off { file: true, ..Default::default() });
        wiki_images(&mut blocks, &notes, None);
        assert!(matches!(&blocks[0].kind, BlockKind::Image { src, .. } if Path::new(src) == root.join("files/att.png")), "{blocks:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
