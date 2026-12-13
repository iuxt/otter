use super::*;
use std::{fmt::Write, ops::Range};

struct Change { old: Range<usize>, new: Range<usize>, remote: bool }

// One line per canonical block, including blank paragraphs. Never diff the
// layout newlines inside a list, a table or a code block.
fn changes(old: &str, new: &str, remote: bool) -> Result<Vec<Change>> {
    let mut options = git2::DiffOptions::new();
    options.context_lines(0).force_text(true);
    let patch = git2::Patch::from_buffers(old.as_bytes(), None, new.as_bytes(), None, Some(&mut options))?;
    let mut changes = Vec::new();
    let range = |start: u32, len: u32| {
        let start = start as usize - usize::from(len != 0);
        start..start + len as usize
    };
    for i in 0..patch.num_hunks() {
        let (h, _) = patch.hunk(i)?;
        let old = range(h.old_start(), h.old_lines());
        let new = range(h.new_start(), h.new_lines());
        if old.len() == new.len() {
            changes.extend(old.zip(new).map(|(a, b)| Change { old: a..a + 1, new: b..b + 1, remote }));
        } else { changes.push(Change { old, new, remote }); }
    }
    Ok(changes)
}

fn apply(base: &[Block], side: &[Block], edits: &[Change], remote: bool) -> Vec<Block> {
    let mut result = vec![];
    let mut pos = edits[0].old.start;
    for edit in edits.iter().filter(|e| e.remote == remote) {
        result.extend_from_slice(&base[pos..edit.old.start]);
        result.extend_from_slice(&side[edit.new.clone()]);
        pos = edit.old.end;
    }
    result.extend_from_slice(&base[pos..]);
    result
}

fn editable(blocks: &[Block]) -> bool {
    blocks.len() == 1 && blocks[0].kind.has_text() && blocks[0].children.is_empty()
        && blocks[0].text.runs.iter().all(|r| r.marks.inline.is_none())
}

pub(super) fn edit(blocks: &mut [Block], value: &str) {
    let rich = &mut blocks[0].text;
    let old = &rich.text;
    let front: usize = old.chars().zip(value.chars()).take_while(|(a,b)| a == b).map(|(c,_)| c.len_utf8()).sum();
    let back: usize = old[front..].chars().rev().zip(value[front..].chars().rev()).take_while(|(a,b)| a == b).map(|(c,_)| c.len_utf8()).sum();
    let mut insert = RichText::default();
    insert.push(&value[front..value.len() - back], rich.marks_at(front));
    rich.replace(front..old.len() - back, &insert);
}

impl MergePlan {
    pub(super) fn merge_body(&mut self, repo: &LibraryRepo, b: &Entry, l: &Entry, r: &Entry) -> Result<()> {
        let (id, title) = (&l.note.id, &l.note.title);
        let mut base = repo.body(b.body)?;
        let mut local = repo.body(l.body)?;
        let mut remote = repo.body(r.body)?;
        let (a, x, y) = (std::mem::take(&mut base.blocks), std::mem::take(&mut local.blocks), std::mem::take(&mut remote.blocks));
        // Display titles belong to the manifest. A stale plain XML title can
        // change on the next save even if the cover and icon did not change.
        if [&base, &local, &remote].iter().all(|d| d.title.runs.iter().all(|r| r.marks == Default::default())) {
            remote.title.clone_from(&local.title);
            base.title.clone_from(&local.title);
        }
        let mut doc = if let Some(header) = merge_value(&base, &remote, &local) { header.clone() } else {
            self.conflicts.push(MergeConflict { id: id.clone(), title: title.clone(), kind: MergeKind::Properties,
                local: MergeSide::text(docxml::serialize(&local)), remote: MergeSide::text(docxml::serialize(&remote)),
                base: Some(MergeSide::text(docxml::serialize(&base))), editable: false, both: false, op: Operation::Header(Box::new(remote)) });
            local
        };
        let mut ids = HashMap::new();
        let mut keys = |blocks: &[Block]| {
            let mut buf = String::new();
            for block in blocks {
                let next = ids.len();
                let id = ids.entry(docxml::serialize_block(block)).or_insert(next);
                writeln!(buf, "{id}").unwrap();
            }
            buf
        };
        let old = keys(&a);
        let mut edits = changes(&old, &keys(&x), false)?;
        edits.extend(changes(&old, &keys(&y), true)?);
        edits.sort_by_key(|e| (e.old.start, e.old.end));
        let mut pos = 0;
        let mut rest = &edits[..];
        while let Some(first) = rest.first() {
            let start = first.old.start;
            let mut end = first.old.end;
            let mut count = 1;
            for e in &rest[1..] {
                if e.old.start >= end && !(start == end && e.old == first.old) { break }
                end = end.max(e.old.end);
                count += 1;
            }
            let (group, next) = rest.split_at(count);
            rest = next;
            let before = (pos < start).then(|| a[start - 1].text.plain_text());
            doc.blocks.extend_from_slice(&a[pos..start]);
            pos = end;
            if count == 1 {
                let side = if first.remote { &y } else { &x };
                doc.blocks.extend_from_slice(&side[first.new.clone()]);
                continue
            }
            let left = apply(&a[..end], &x, group, false);
            let right = apply(&a[..end], &y, group, true);
            let offset = doc.blocks.len();
            if keys(&left) != keys(&right) {
                let after = (end < rest.first().map_or(a.len(), |e| e.old.start)).then(|| a[end].text.plain_text());
                let side = |blocks: &[Block], entry: &Entry| -> Result<MergeSide> {
                    let mut preview = blocks.to_vec();
                    for block in &mut preview {
                        changes::preview_sources(block, &mut |src, image| {
                            let pointer = entry.assets.get(src).and_then(|oid| repo.repo.find_blob(*oid).ok())
                                .and_then(|blob| Pointer::parse(blob.content()).ok().flatten());
                            *src = pointer.map(|p| if image { repo.preview_asset(src, &p).unwrap_or_default() } else { p.drawing_source() }).unwrap_or_default();
                            Ok(())
                        })?;
                    }
                    Ok(MergeSide { context: [before.clone(), after.clone()], text: blocks.iter().map(|b| b.text.plain_text()).collect::<Vec<_>>().join("\n"),
                        blocks: preview, deleted: blocks.is_empty(), ..Default::default() })
                };
                self.conflicts.push(MergeConflict { id: id.clone(), title: title.clone(), kind: MergeKind::Body,
                    local: side(&left, l)?, remote: side(&right, r)?, base: Some(side(&a[start..end], b)?),
                    editable: (left.is_empty() || editable(&left)) && (right.is_empty() || editable(&right)),
                    both: !left.is_empty() && !right.is_empty(), op: Operation::Body { range: offset..offset + left.len(), remote: right } });
            }
            doc.blocks.extend(left);
        }
        doc.blocks.extend_from_slice(&a[pos..]);
        self.bodies.insert(id.clone(), doc);
        Ok(())
    }
}
