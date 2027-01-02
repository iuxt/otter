//! Shared library manifest. Every document has a fixed body path and an optional parent.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use crate::store::{InfoRow, Meta, PageWidth};

/// Version of the shared manifest and its on-disk library layout.
pub const VERSION: u32 = 6;
pub const FILE: &str = "metadata.json";
pub const NOTES: &str = "Notes";
pub(crate) const MAX_BYTES: usize = 16 << 20;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub notes: Vec<Note>,
    #[serde(default)] pub trash: Vec<Deleted>,
    #[serde(flatten)] pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for Manifest {
    fn default() -> Self { Self { version: VERSION, notes: vec![], trash: vec![], extra: BTreeMap::new() } }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub title: String,
    pub filename: String,
    #[serde(rename = "parentId", default)] pub parent: Option<String>,
    #[serde(rename = "createdAt", default, with = "timestamp")] pub created: u64,
    #[serde(rename = "updatedAt", default, with = "timestamp")] pub modified: u64,
    #[serde(default, skip_serializing_if = "Options::is_default")] pub options: Options,
    #[serde(flatten)] pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Deleted {
    pub id: String,
    pub title: String,
    pub filename: String,
    #[serde(rename = "parentId", default)] pub parent: Option<String>,
    #[serde(rename = "createdAt", default, with = "timestamp")] pub created: u64,
    #[serde(rename = "updatedAt", default, with = "timestamp")] pub modified: u64,
    #[serde(rename = "deletedAt", with = "timestamp")] pub deleted: u64,
    #[serde(rename = "rootId", default, skip_serializing_if = "Option::is_none")] pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Options::is_default")] pub options: Options,
    #[serde(flatten)] pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    #[serde(skip_serializing_if = "std::ops::Not::not")] pub pinned: bool,
    #[serde(skip_serializing_if = "zero")] pub starred: u64,
    #[serde(skip_serializing_if = "zero")] pub order: u64,
    #[serde(skip_serializing_if = "Option::is_none")] pub root_order: Option<u64>,
    #[serde(skip_serializing_if = "PageWidth::is_standard")] pub width: PageWidth,
    pub catalogue_closed: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")] pub reading: bool,
    #[serde(skip_serializing_if = "InfoRow::is_default")] pub info: InfoRow,
    #[serde(skip_serializing_if = "std::ops::Not::not")] pub refs_hidden: bool,
    #[serde(flatten)] pub extra: BTreeMap<String, serde_json::Value>,
}

fn zero(n: &u64) -> bool { *n == 0 }
impl Default for Options {
    fn default() -> Self { Self::of(&Meta::default()) }
}
impl Options {
    pub fn of(m: &Meta) -> Self { Self { pinned: m.pinned, starred: m.starred, order: m.order, root_order: m.root_order, width: m.width,
        catalogue_closed: m.catalogue_closed, reading: m.reading, info: m.info, refs_hidden: m.refs_hidden, extra: BTreeMap::new() } }
    fn is_default(&self) -> bool { *self == Self::default() }
    fn meta(&self) -> Meta { Meta { pinned: self.pinned, starred: self.starred, order: self.order, root_order: self.root_order, width: self.width,
        catalogue_closed: self.catalogue_closed, reading: self.reading, info: self.info, refs_hidden: self.refs_hidden, ..Default::default() } }
}

impl Deleted {
    pub fn body_rel(&self) -> String { format!("{NOTES}/{}", self.filename) }
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        Self::check_size(bytes.len())?;
        let manifest: Self = serde_json::from_slice(bytes).context("metadata.json 清单无效")?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub(crate) fn check_size(len: usize) -> Result<()> {
        ensure!(len <= MAX_BYTES, "文档库清单超过大小限制");
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.version == VERSION, "不支持的文档库清单版本（当前为 {}，需要 {}）", self.version, VERSION);
        ensure!(!self.extra.contains_key("folders"), "清单中不能包含旧文件夹");
        let mut ids = HashSet::new();
        let mut insert = |id: &str| -> Result<()> {
            ensure!(uuid::Uuid::parse_str(id).is_ok_and(|u| u.to_string() == id) && ids.insert(id.to_string()), "清单中存在无效或重复的 UUID"); Ok(())
        };
        let mut parents = HashMap::new();
        for n in &self.notes {
            insert(&n.id)?;
            validate_filename(&n.id, &n.filename)?;
            ensure!(!n.extra.contains_key("folderId"), "清单须使用 parentId 表示父文档");
            parents.insert(n.id.as_str(), n.parent.as_deref());
        }
        validate_parents(&parents, false)?;

        let mut deleted_parents = HashMap::new();
        for t in &self.trash {
            insert(&t.id)?;
            validate_filename(&t.id, &t.filename)?;
            ensure!(!t.extra.contains_key("folderId"), "清单须使用 parentId 表示父文档");
            deleted_parents.insert(t.id.as_str(), t.parent.as_deref());
        }
        validate_parents(&deleted_parents, true)
    }

    pub fn index(&self) -> HashMap<String, Meta> {
        let mut index = HashMap::new();
        for n in &self.notes {
            index.insert(n.id.clone(), Meta { parent: n.parent.clone(), created: n.created, modified: n.modified,
                name: Some(n.title.clone()), rel: format!("{NOTES}/{}", n.filename), ..n.options.meta() });
        }
        index
    }

    pub fn deleted_meta(t: &Deleted) -> Meta {
        Meta { parent: t.parent.clone(), created: t.created, modified: t.modified,
            name: Some(t.title.clone()),
            rel: t.body_rel(), ..t.options.meta() }
    }

    pub fn update(&self, index: &HashMap<String, Meta>, trash: impl Iterator<Item = Deleted>) -> Self {
        let mut next = Self { extra: self.extra.clone(), ..Default::default() };
        for (id, m) in index {
            next.notes.push(Note { id: id.clone(), title: m.name.clone().unwrap_or_default(), filename: format!("{id}.xml"),
                parent: m.parent.clone(), created: m.created, modified: m.modified, options: Options::of(m), extra: BTreeMap::new() });
        }
        next.trash = trash.collect();
        // Extension fields follow their UUID across trash and restore, independently of Meta.
        let extras: HashMap<_, _> = self.notes.iter().map(|n| (&n.id, (&n.extra, &n.options.extra)))
            .chain(self.trash.iter().map(|t| (&t.id, (&t.extra, &t.options.extra)))).collect();
        for (id, fields, options) in next.notes.iter_mut().map(|n| (&n.id, &mut n.extra, &mut n.options.extra))
            .chain(next.trash.iter_mut().map(|t| (&t.id, &mut t.extra, &mut t.options.extra))) {
            if let Some((extra, opts)) = extras.get(id) { fields.clone_from(extra); options.clone_from(opts); }
        }
        // Explicit order fields determine the sidebar; stable id ordering minimizes Git noise.
        next.notes.sort_by(|a, b| a.id.cmp(&b.id));
        next.trash.sort_by(|a, b| a.id.cmp(&b.id)); next
    }
}

fn validate_parents<'a>(parents: &HashMap<&'a str, Option<&'a str>>, allow_missing: bool) -> Result<()> {
    let mut complete = HashSet::new();
    for &id in parents.keys() {
        if complete.contains(id) { continue }
        let mut seen = HashSet::new();
        let mut next = Some(id);
        while let Some(id) = next {
            if complete.contains(id) { break }
            ensure!(seen.insert(id), "文档层级不能包含循环");
            next = match parents.get(id) {
                Some(parent) => *parent,
                None if allow_missing => break,
                None => anyhow::bail!("父文档不存在"),
            };
        }
        complete.extend(seen);
    }
    Ok(())
}

pub fn validate_filename(id: &str, filename: &str) -> Result<()> {
    ensure!(filename == format!("{id}.xml"), "文章文件名必须是固定 UUID.xml"); Ok(())
}

mod timestamp {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};
    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        let time = i64::try_from(*value).ok().and_then(|v| OffsetDateTime::from_unix_timestamp(v).ok()).ok_or_else(|| serde::ser::Error::custom("无效时间戳"))?;
        serializer.serialize_str(&time.format(&Rfc3339).map_err(serde::ser::Error::custom)?)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let text = String::deserialize(deserializer)?;
        OffsetDateTime::parse(&text, &Rfc3339).map_err(D::Error::custom)
            .and_then(|time| u64::try_from(time.unix_timestamp()).map_err(D::Error::custom))
    }
}
