use crate::app::{View, Workspace};
use gpui::*;

impl Workspace {
    /// 新建文档 under `parent` (None = top level), opened and focused.
    pub(crate) fn create_doc(&mut self, parent: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let retry_parent = parent.clone();
        if !self.save_before(cx, move |w, window, cx| w.create_doc(retry_parent.clone(), window, cx)) { return; }
        let file_before = self.store.track_file_changes();
        let doc = crate::model::Document::default();
        let made = self.store.create_from_in(&doc, parent.as_deref());
        match made {
            Ok(id) => {
                self.close_search(window, cx);
                self.doc_info = None;
                self.home.sort_menu = false;
                self.entries = self.store.list();
                self.sort();
                match &parent { Some(p) => { self.expanded.insert(p.clone()); } None => self.folded[1] = false }
                self.search.update(cx, |s, cx| s.set_text("", cx));
                self.open(&id, window, cx);
                if let Some(ed) = &self.editor { ed.read(cx).focus(window); }
            }
            Err(e) => self.status = crate::app::SaveStatus::Failed(crate::localized_format!("新建失败：{}", "Could not create document: {}", crate::settings::diagnostic(&e.to_string()))),
        }
        self.remember_files(file_before, crate::settings::tr("新建文档", "New document"));
        cx.notify();
    }

    pub(crate) fn creation_parent(&self) -> Option<String> {
        if self.view != View::Doc || self.trash_document { return None; }
        self.current.as_ref().and_then(|id| self.entries.iter().find(|e| &e.id == id)).and_then(|e| e.meta.parent.clone())
    }

    pub(crate) fn new_child(&mut self, parent: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.row_menu = None;
        self.close_doc_menu(cx);
        self.create_doc(Some(parent.to_string()), window, cx);
    }
}
