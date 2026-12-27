//! Committed drawing data in paint order, with sparse overrides during a gesture.
use super::*;
use otter_excalidraw::render::shape::linear_label_hole;

#[derive(Clone, Copy)]
pub(super) struct Geometry {
    pub bounds: scene::Bounds,
    overflow: f64,
    pub pivot: World,
    pub angle: f64,
    pub frame: Option<usize>,
    pub is_frame: bool,
}

impl Geometry {
    fn new(e: &Element, drawables: &[Drawable]) -> Self {
        let bounds = element_bounds(e); let pivot = element_center(e); let angle = e.base().angle;
        // Bézier curves stay within the hull of their control points. Include rough
        // strokes and miter joins before culling. Text and rasters keep the old margin.
        let mut overflow = 0_f64;
        for d in drawables {
            if d.text.is_some() || d.image.is_some() { overflow = f64::INFINITY; break; }
            let extra = d.options.stroke_width * f64::from(StrokeOptions::default().miter_limit);
            let mut include = |x, y| {
                let p = World::new(x, y).rotate(angle, pivot);
                overflow = overflow.max((bounds.min_x - p.x).max(p.x - bounds.max_x)
                    .max(bounds.min_y - p.y).max(p.y - bounds.max_y) + extra);
            };
            for op in d.sets.iter().flatten().chain(d.fill_path.iter().flatten()).chain(d.ink.iter().flatten()) {
                match *op {
                    Op::MoveTo(x, y) | Op::LineTo(x, y) => include(x, y),
                    Op::QuadraticTo(a, b, x, y) => { include(a,b); include(x,y); }
                    Op::CubicTo(a, b, c, d, x, y) => { include(a,b); include(c,d); include(x,y); }
                    Op::Close => {}
                }
            }
        }
        Self { bounds, overflow, pivot, angle, frame: None, is_frame: matches!(e, Element::Frame(_) | Element::MagicFrame(_)) }
    }

    pub(super) fn in_view(&self, view: &scene::Bounds, zoom: f64) -> bool {
        view.expand((self.overflow + 2. / zoom).min(96. / zoom)).intersects(&self.bounds)
    }
}

pub(super) struct ElementPaint {
    pub drawables: Rc<Vec<Drawable>>,
    pub hole: Option<scene::Bounds>,
    pub geometry: Geometry,
}

type Paths = Vec<(Path<Pixels>, Hsla)>;

// Tessellate dense vector layers in parallel, leaving text, images, clipped labels
// and any failed worker launches on the normal paint path. GPUI still receives
// each element in the original order and with the original frame mask.
pub(super) fn prepare_paths(visible: &[(usize, &ElementPaint)], origin: Point<Pixels>, zoom: f64, dark: bool) -> Vec<(usize, Option<Paths>)> {
    if visible.len() < 256 { return Vec::new(); }
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    if workers < 2 { return Vec::new(); }
    let jobs = visible.iter().filter_map(|&(i, art)| {
        if art.hole.is_some() || art.drawables.iter().any(|d| d.text.is_some() || d.image.is_some() || d.ink.is_some()) { return None; }
        Some((i, art.geometry, art.drawables.as_slice()))
    }).take(4096).collect::<Vec<_>>();
    if jobs.len() < 256 { return Vec::new(); }
    let mut prepared: Vec<_> = jobs.iter().map(|&(i, _, _)| (i, None)).collect();
    let build = |jobs: &[(usize, Geometry, &[Drawable])], batch: &mut [(usize, Option<Paths>)]| {
        for ((_, g, drawables), (_, result)) in jobs.iter().zip(batch) {
            let map = |p: World| {
                let p = p.rotate(g.angle, g.pivot);
                origin + point(px((p.x * zoom) as f32), px((p.y * zoom) as f32))
            };
            let mut paths = Vec::new();
            for d in *drawables { vector_paths(d, map, zoom, dark, |path, color| paths.push((path, color))); }
            *result = Some(paths);
        }
    };
    std::thread::scope(|scope| {
        let size = jobs.len().div_ceil(workers);
        let mut chunks = jobs.chunks(size).zip(prepared.chunks_mut(size));
        let first = chunks.next().unwrap();
        for (jobs, batch) in chunks {
            let _ = std::thread::Builder::new().spawn_scoped(scope, move || build(jobs, batch));
        }
        build(first.0, first.1);
    });
    prepared
}

struct CachedElement {
    // Binding and text layout can update an element without touching its file version.
    source: Rc<Element>,
    paint: ElementPaint,
}

#[derive(Default)]
pub(super) struct DrawingPaint {
    elements: Vec<CachedElement>,
    indices: HashMap<String, usize>,
}

impl DrawingPaint {
    pub(super) fn rebuild(&self, doc: &Scene) -> Self {
        let indices: HashMap<_, _> = doc.elements.iter().enumerate().map(|(i, e)| (e.id().to_owned(), i)).collect();
        let elements = doc.elements.iter().map(|e| {
            let old = self.indices.get(e.id()).map(|&i| &self.elements[i]).filter(|old| *old.source == *e);
            let source = old.map_or_else(|| Rc::new(e.clone()), |old| old.source.clone());
            let drawables = old.map_or_else(|| draw(e), |old| old.paint.drawables.clone());
            let mut geometry = old.map_or_else(|| Geometry::new(e, &drawables), |old| old.paint.geometry);
            geometry.frame = e.base().frame_id.as_deref().and_then(|id| indices.get(id).copied());
            let hole = label_hole(e, doc, &indices);
            CachedElement { source, paint: ElementPaint { drawables, hole, geometry } }
        }).collect();
        Self { elements, indices }
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &ElementPaint> {
        self.elements.iter().map(|entry| &entry.paint)
    }

    pub(super) fn get(&self, index: usize) -> &ElementPaint { &self.elements[index].paint }

    // Gesture previews preserve element IDs and order. Refer to their geometry by the
    // same index so a changed frame also clips its unchanged children in the preview.
    pub(super) fn preview(&self, doc: &Scene) -> HashMap<usize, ElementPaint> {
        debug_assert_eq!(self.elements.len(), doc.elements.len());
        self.elements.iter().zip(&doc.elements).enumerate().filter_map(|(i, (old, e))| {
            debug_assert_eq!(old.source.id(), e.id());
            let changed = *old.source != *e;
            let hole = label_hole(e, doc, &self.indices);
            if !changed && hole == old.paint.hole { return None; }
            let mut geometry = old.paint.geometry;
            let drawables = if changed {
                let drawables = draw(e);
                geometry = Geometry::new(e, &drawables);
                geometry.frame = e.base().frame_id.as_deref().and_then(|id| self.indices.get(id).copied());
                drawables
            } else { old.paint.drawables.clone() };
            Some((i, ElementPaint { drawables, hole, geometry }))
        }).collect()
    }
}

fn draw(e: &Element) -> Rc<Vec<Drawable>> {
    if e.is_deleted() { Rc::default() } else { Rc::new(render_element(e)) }
}

fn label_hole(e: &Element, doc: &Scene, indices: &HashMap<String, usize>) -> Option<scene::Bounds> {
    if e.is_deleted() { return None; }
    linear_label_hole(e, |id| indices.get(id).map(|&i| &doc.elements[i]).filter(|label| !label.is_deleted()))
}

#[cfg(test)]
mod tests {
    use super::{DrawingPaint, ElementPaint, ElementOptions, Scene, World, Rc, factory, scene, Arrowhead, element_bounds, element_center};
    use scene::element::{BoundElement, BoundElementType};
    use otter_excalidraw::render::shape::render_element_with_lookup;

    #[test]
    fn drawing_view_keeps_overlapping_strokes_but_culls_distant_vectors() {
        let options = ElementOptions { stroke_width: 12., roughness: 0., ..Default::default() };
        let doc = Scene { elements: vec![factory::new_rectangle(0., 0., 100., 100., &options),
            factory::new_text(0., 0., "label", 20., &options)] };
        let paint = DrawingPaint::default().rebuild(&doc);
        let rect = paint.get(0).geometry;
        assert!(rect.in_view(&scene::Bounds::new(105., 0., 200., 100.), 1.));
        assert!(!rect.in_view(&scene::Bounds::new(175., 0., 200., 100.), 1.));
        let label = paint.get(1).geometry;
        let edge = label.bounds.max_x;
        assert!(label.in_view(&scene::Bounds::new(edge + 75., 0., edge + 100., 100.), 1.));
    }

    #[test]
    fn drawing_paint_clips_the_stroke_of_a_child_just_inside_its_frame() {
        // Excalidraw's frame test expects clipping even when only the stroke can overflow.
        // https://github.com/excalidraw/excalidraw/blob/2c3dcc06ec807e81ab9437eceb1a8f7a3c590743/packages/element/tests/frame.test.tsx#L228-L247
        let options = ElementOptions::default();
        let frame = factory::new_frame(0., 0., 150., 100., None, &options);
        let inset = 1e-7;
        let mut child = factory::new_rectangle(inset, inset, 150. - 2. * inset, 100. - 2. * inset, &options);
        child.base_mut().frame_id = Some(frame.id().into());
        let doc = Scene { elements: vec![child, frame] };
        let paint = DrawingPaint::default().rebuild(&doc);
        let child = paint.get(0);
        let clip = paint.get(child.geometry.frame.unwrap()).geometry.bounds;
        assert_eq!(clip, scene::Bounds::new(0., 0., 150., 100.));
        assert!(child.geometry.bounds.min_x > clip.min_x);
        assert!(child.geometry.bounds.min_y > clip.min_y);
        assert!(child.geometry.bounds.max_x < clip.max_x);
        assert!(child.geometry.bounds.max_y < clip.max_y);
    }

    #[test]
    fn drawing_paint_matches_full_render_for_label_frame_and_undo() {
        let options = ElementOptions::default();
        let frame = factory::new_frame(0., 0., 220., 140., Some("Frame".into()), &options);
        let mut arrow = factory::new_arrow(vec![World::new(20., 60.), World::new(230., 100.)],
            None, Some(Arrowhead::Arrow), &options);
        let mut label = factory::new_text(40., 60., "Arrow label", 16., &options);
        let other = factory::new_rectangle(320., 0., 60., 60., &options);
        arrow.base_mut().angle = 0.2;
        arrow.base_mut().frame_id = Some(frame.id().into());
        arrow.base_mut().bound_elements = Some(vec![BoundElement { id: label.id().into(), kind: BoundElementType::Text }]);
        label.base_mut().frame_id = Some(frame.id().into());
        let original = Scene { elements: vec![frame, arrow, label, other] };
        let base = DrawingPaint::default().rebuild(&original);

        let check = |i: usize, paint: &ElementPaint, doc: &Scene| {
            let lookup = doc.non_deleted().map(|e| (e.id(), e)).collect();
            let e = &doc.elements[i];
            let (drawables, hole) = if e.is_deleted() { (vec![], None) } else { render_element_with_lookup(e, &lookup) };
            assert_eq!(*paint.drawables, drawables);
            assert_eq!(paint.hole, hole);
            assert_eq!(paint.geometry.bounds, element_bounds(e));
            assert_eq!(paint.geometry.pivot, element_center(e));
            assert_eq!(paint.geometry.angle, e.base().angle);
            assert_eq!(paint.geometry.frame, e.base().frame_id.as_deref().and_then(|id| doc.elements.iter().position(|frame| frame.id() == id)));
        };

        let mut edited = original.clone();
        // Binding and layout can move an element without changing its version.
        edited.elements[2].base_mut().x += 80.;
        edited.elements[0].base_mut().width -= 50.;
        let preview = base.preview(&edited);
        assert_eq!(preview.len(), 3);
        assert_eq!(preview[&1].geometry.frame, Some(0));
        assert_ne!(preview[&0].geometry.bounds, base.get(0).geometry.bounds);
        assert_ne!(preview[&1].hole, base.get(1).hole);
        assert!(Rc::ptr_eq(&preview[&1].drawables, &base.get(1).drawables));
        for i in 0..4 { check(i, preview.get(&i).unwrap_or_else(|| base.get(i)), &edited); }

        edited.elements.swap(0, 3);
        let committed = base.rebuild(&edited);
        for (i, paint) in committed.iter().enumerate() { check(i, paint, &edited); }
        assert!(Rc::ptr_eq(&committed.get(0).drawables, &base.get(3).drawables));
        assert!(Rc::ptr_eq(&committed.get(1).drawables, &base.get(1).drawables));
        assert_eq!(committed.get(1).geometry.frame, Some(3));

        edited.elements[2].base_mut().is_deleted = true;
        let deleted = committed.rebuild(&edited);
        assert_eq!(deleted.get(1).hole, None);
        assert!(Rc::ptr_eq(&deleted.get(1).drawables, &base.get(1).drawables));
        let undone = deleted.rebuild(&original);
        for (i, paint) in undone.iter().enumerate() { check(i, paint, &original); }
    }
}
