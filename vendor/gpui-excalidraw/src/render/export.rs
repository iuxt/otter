use std::{collections::HashMap, fmt::Write, sync::OnceLock};

use resvg::{tiny_skia, usvg};

use crate::{
    core::{
        bounds::{Bounds, element_bounds},
        element::Element,
        scene::{BinaryFileData, Scene},
        types::{FillStyle, FontFamily},
    },
    render::shape::{Drawable, Op, Rgba, render_element, render_element_with_lookup},
};

pub type BinaryFiles = HashMap<String, BinaryFileData>;

pub const DEFAULT_EXPORT_PADDING: f64 = 10.0;

/// PNG `tEXt` keyword upstream uses to carry the scene payload.
pub const PNG_SCENE_KEYWORD: &str = "application/vnd.excalidraw+json";

const DARK_MODE_INVERT_PERCENT: f64 = 93.0;
const DARK_MODE_HUE_ROTATE_DEGREES: f64 = 180.0;

/// Upstream darkens exports with the CSS filter `invert(93%) hue-rotate(180deg)`
/// rather than swapping palettes, so a yellow sticky note comes out dark olive
/// and a white background comes out #121212. Replicating the same maths keeps our
/// SVG and PNG pixel-identical to theirs.
pub fn dark_mode_color(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    let percent = DARK_MODE_INVERT_PERCENT / 100.0;
    let invert = |channel: f64| {
        (channel * (1.0 - percent) + (255.0 - channel) * percent)
            .round()
            .clamp(0.0, 255.0)
    };
    let (r, g, b) = (
        invert(r as f64) / 255.0,
        invert(g as f64) / 255.0,
        invert(b as f64) / 255.0,
    );

    let radians = DARK_MODE_HUE_ROTATE_DEGREES.to_radians();
    let (cos, sin) = (radians.cos(), radians.sin());
    let m = [
        0.213 + cos * 0.787 - sin * 0.213,
        0.715 - cos * 0.715 - sin * 0.715,
        0.072 - cos * 0.072 + sin * 0.928,
        0.213 - cos * 0.213 + sin * 0.143,
        0.715 + cos * 0.285 + sin * 0.140,
        0.072 - cos * 0.072 - sin * 0.283,
        0.213 - cos * 0.213 - sin * 0.787,
        0.715 - cos * 0.715 + sin * 0.715,
        0.072 + cos * 0.928 + sin * 0.072,
    ];
    let channel = |value: f64| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    (
        channel(r * m[0] + g * m[1] + b * m[2]),
        channel(r * m[3] + g * m[4] + b * m[5]),
        channel(r * m[6] + g * m[7] + b * m[8]),
    )
}

/// The same filter applied to a `#rrggbb` string, used for the export background
/// and by the Mermaid preview when the dark theme is active.
pub(crate) fn dark_mode_hex(color: &str) -> String {
    let rgba = Rgba::from_hex(color);
    let (r, g, b) = dark_mode_color(
        (rgba.r * 255.0).round() as u8,
        (rgba.g * 255.0).round() as u8,
        (rgba.b * 255.0).round() as u8,
    );
    format!("#{:02x}{:02x}{:02x}", r, g, b)
}

/// Attach the scene JSON to an encoded PNG as a `tEXt` chunk placed right
/// before `IEND`, which is where readers expect to find it.
pub fn embed_png_scene_data(png: &[u8], scene_json: &str) -> Vec<u8> {
    if png.len() < 12 {
        return png.to_vec();
    }
    let mut data = Vec::with_capacity(PNG_SCENE_KEYWORD.len() + 1 + scene_json.len());
    data.extend_from_slice(PNG_SCENE_KEYWORD.as_bytes());
    data.push(0);
    data.extend_from_slice(scene_json.as_bytes());

    let mut chunk = Vec::with_capacity(data.len() + 12);
    chunk.extend_from_slice(&(data.len() as u32).to_be_bytes());
    chunk.extend_from_slice(b"tEXt");
    chunk.extend_from_slice(&data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(b"tEXt");
    crc_input.extend_from_slice(&data);
    chunk.extend_from_slice(&crc32(&crc_input).to_be_bytes());

    // The last 12 bytes are the (empty) IEND chunk; splice ours in ahead of it.
    let split = png.len() - 12;
    let mut out = Vec::with_capacity(png.len() + chunk.len());
    out.extend_from_slice(&png[..split]);
    out.extend_from_slice(&chunk);
    out.extend_from_slice(&png[split..]);
    out
}

/// Attach the scene JSON to an SVG document as a `<metadata>` element.
pub fn embed_svg_scene_data(svg: &str, scene_json: &str) -> String {
    let meta = format!(
        "<metadata id=\"excalidraw-scene\">{}</metadata>",
        escape_xml(scene_json)
    );
    match svg.rfind("</svg>") {
        Some(index) => format!("{}{meta}{}", &svg[..index], &svg[index..]),
        None => svg.to_string(),
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

pub struct SvgExporter;

fn raster_size(size: usvg::Size, scale: f32, max_edge: u32) -> (f32, u32, u32) {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let scale = scale.min(max_edge.clamp(1, 4096) as f32 / size.width().max(size.height()));
    let width = (size.width() * scale).ceil().max(1.0) as u32;
    let height = (size.height() * scale).ceil().max(1.0) as u32;
    (scale, width, height)
}

// quiet.md: save the layout dimensions without allocating or encoding pixels.
pub fn raster_dimensions(svg: &str, scale: f32) -> Result<(u32, u32), String> {
    let tree = usvg::Tree::from_str(svg, svg_options()).map_err(|e| e.to_string())?;
    let (_, width, height) = raster_size(tree.size(), scale, 2048);
    Ok((width, height))
}

pub fn intrinsic_svg_size(svg: &str) -> Result<(u32, u32), String> {
    let tree = usvg::Tree::from_str(svg, svg_options()).map_err(|e| e.to_string())?;
    let size = tree.size().to_int_size();
    Ok((size.width(), size.height()))
}

pub fn sample_svg(svg: &str, x: f32, y: f32) -> Option<[u8; 4]> {
    let tree = usvg::Tree::from_str(svg, svg_options()).ok()?;
    let mut pixel = tiny_skia::Pixmap::new(1, 1)?;
    resvg::render(&tree, tiny_skia::Transform::from_translate(-x, -y), &mut pixel.as_mut());
    let c = pixel.pixel(0, 0)?.demultiply();
    Some([c.red(), c.green(), c.blue(), c.alpha()])
}

// quiet.md: display the raster directly in memory.
pub type RasterPixmap = tiny_skia::Pixmap;

pub fn rasterize_pixels(svg: &str, scale: f32, max_edge: u32) -> Result<tiny_skia::Pixmap, String> {
    let tree = usvg::Tree::from_str(svg, svg_options()).map_err(|e| e.to_string())?;
    render_tree(&tree, scale, max_edge)
}

// Use the same parsed tree for the preview and the three PNG sizes.
pub fn export_preview(svg: &str, max_edge: u32) -> Result<(RasterPixmap, [(u32, u32); 3]), String> {
    let tree = usvg::Tree::from_str(svg, svg_options()).map_err(|e| e.to_string())?;
    let sizes = [1., 2., 3.].map(|scale| {
        let (_, w, h) = raster_size(tree.size(), scale, 4096);
        (w, h)
    });
    Ok((render_tree(&tree, 3., max_edge)?, sizes))
}

fn render_tree(tree: &usvg::Tree, scale: f32, max_edge: u32) -> Result<RasterPixmap, String> {
    let (scale, width, height) = raster_size(tree.size(), scale, max_edge);
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| format!("invalid pixmap size {width}x{height}"))?;
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Ok(pixmap)
}

pub fn rasterize_png(svg: &str, scale: f32) -> Result<Vec<u8>, String> {
    rasterize_pixels(svg, scale, 2048)?.encode_png().map_err(|e| e.to_string())
}

pub fn rasterize_svg(svg: &[u8], scale: f32) -> Result<Vec<u8>, String> {
    let text = std::str::from_utf8(svg).map_err(|e| e.to_string())?;
    rasterize_png(text, scale)
}

pub fn export_png(scene: &Scene, background: &str, scale: f32) -> Result<Vec<u8>, String> {
    export_png_with_files(scene, background, scale, &BinaryFiles::new())
}

pub fn export_png_with_files(
    scene: &Scene,
    background: &str,
    scale: f32,
    files: &BinaryFiles,
) -> Result<Vec<u8>, String> {
    export_png_with_options(scene, background, scale, files, false)
}

pub fn export_png_with_options(
    scene: &Scene,
    background: &str,
    scale: f32,
    files: &BinaryFiles,
    dark_mode: bool,
) -> Result<Vec<u8>, String> {
    rasterize_png(
        &SvgExporter::export_with_options(scene, background, files, dark_mode),
        scale,
    )
}

fn svg_options() -> &'static usvg::Options<'static> {
    static OPTIONS: OnceLock<usvg::Options<'static>> = OnceLock::new();
    OPTIONS.get_or_init(|| {
        let mut options = usvg::Options::default();
        // quiet.md: images in drawings are embedded; never resolve external paths.
        options.image_href_resolver.resolve_string = Box::new(|_, _| None);
        {
            let db = options.fontdb_mut();
            db.load_system_fonts();
            for &(_, data) in crate::fonts::BUNDLED {
                db.load_font_data(data.to_vec());
            }
        }
        options
    })
}

/// Bounds of the exported root elements. Clipped frame children cannot enlarge the image.
pub fn visible_bounds(scene: &Scene, show_frames: bool) -> Option<crate::core::Bounds> {
    let is_frame = |e: &Element| matches!(e, Element::Frame(_) | Element::MagicFrame(_));
    let frames: std::collections::HashSet<_> = if show_frames {
        scene.non_deleted().filter(|e| is_frame(e)).map(Element::id).collect()
    } else { std::collections::HashSet::new() };
    scene.non_deleted().filter(|e| {
        if show_frames { !e.base().frame_id.as_deref().is_some_and(|id| frames.contains(id)) }
        else { !is_frame(e) }
    }).map(element_bounds).reduce(|a,b| a.union(&b))
}

impl SvgExporter {
    pub fn export(scene: &Scene, background: &str) -> String {
        Self::export_with_files(scene, background, &BinaryFiles::new())
    }

    pub fn export_with_files(scene: &Scene, background: &str, files: &BinaryFiles) -> String {
        Self::export_with_options(scene, background, files, false)
    }

    pub fn export_with_options(
        scene: &Scene,
        background: &str,
        files: &BinaryFiles,
        dark_mode: bool,
    ) -> String {
        Self::export_region(scene, background, files, dark_mode, true, None)
    }

    /// Render either the scene or the exact area of a selected frame.
    pub fn export_region(scene: &Scene, background: &str, files: &BinaryFiles, dark_mode: bool,
        show_frames: bool, region: Option<crate::core::Bounds>) -> String {
        let elements: Vec<&Element> = scene.non_deleted().filter(|e| {
            (show_frames && region.is_none()) || !matches!(e, Element::Frame(_) | Element::MagicFrame(_))
        }).collect();
        let bounds = region.or_else(|| visible_bounds(scene, show_frames)).unwrap_or(crate::core::Bounds::new(0.0, 0.0, 100.0, 100.0));
        let padding = if region.is_some() { 0.0 } else { DEFAULT_EXPORT_PADDING };
        let width = (bounds.width() + padding * 2.0).max(1.0);
        let height = (bounds.height() + padding * 2.0).max(1.0);
        let ox = bounds.min_x - padding;
        let oy = bounds.min_y - padding;

        let mut svg = String::new();
        let _ = write!(
            svg,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" overflow=\"hidden\" width=\"{:.1}\" height=\"{:.1}\" viewBox=\"{:.1} {:.1} {:.1} {:.1}\">",
            width, height, ox, oy, width, height
        );

        if !crate::core::color::is_transparent(background) {
            let fill = if dark_mode {
                dark_mode_hex(background)
            } else {
                escape_xml(background)
            };
            let _ = write!(
                svg,
                "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{}\"/>",
                ox, oy, width, height, fill
            );
        }

        let view = Bounds::new(ox, oy, ox + width, oy + height);
        let lookup: HashMap<&str, &Element> = elements.iter().map(|e| (e.id(), *e)).collect();
        for (n, element) in elements.iter().enumerate() {
            let base = element.base();
            let clip = base.frame_id.as_deref().and_then(|id| lookup.get(id)).filter(|e| matches!(e, Element::Frame(_) | Element::MagicFrame(_)));
            if let Some(frame) = clip {
                let b = frame.base();
                let _ = write!(svg, "<defs><clipPath id=\"quiet-frame-{n}\"><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"/></clipPath></defs><g clip-path=\"url(#quiet-frame-{n})\">", b.x, b.y, b.width, b.height);
            }
            if base.angle != 0.0 {
                let _ = write!(svg, "<g transform=\"rotate({} {} {})\">", base.angle.to_degrees(), base.x + base.width / 2.0, base.y + base.height / 2.0);
            }
            if let Element::Image(image) = element && (image.crop.is_some() || image.scale != [1.0, 1.0]) {
                write_transformed_image(&mut svg, image, files);
            } else {
                let (drawables, hole) = render_element_with_lookup(element, &lookup);
                for (i, d) in drawables.iter().enumerate() {
                    if let Some(hole) = hole.filter(|hole| i == 0 && view.intersects(hole)) {
                        let _ = write!(svg, "<defs><clipPath id=\"quiet-label-{n}\"");
                        if base.angle != 0.0 {
                            let _ = write!(svg, " transform=\"rotate({} {} {})\"", -base.angle.to_degrees(), base.x + base.width / 2.0, base.y + base.height / 2.0);
                        }
                        let cut = Bounds::new(hole.min_x.max(view.min_x), hole.min_y.max(view.min_y),
                            hole.max_x.min(view.max_x), hole.max_y.min(view.max_y));
                        let _ = write!(svg, "><path clip-rule=\"evenodd\" d=\"");
                        for b in [view, cut] {
                            let _ = write!(svg, "M{} {}H{}V{}H{}Z", b.min_x, b.min_y, b.max_x, b.max_y, b.min_x);
                        }
                        let _ = write!(svg, "\"/></clipPath></defs><g clip-path=\"url(#quiet-label-{n})\">");
                        write_drawable(&mut svg, d, files, dark_mode);
                        svg.push_str("</g>");
                    } else {
                        write_drawable(&mut svg, d, files, dark_mode);
                    }
                }
            }
            if base.angle != 0.0 { svg.push_str("</g>"); }
            if clip.is_some() { svg.push_str("</g>"); }
        }

        svg.push_str("</svg>");
        svg
    }

    pub fn export_element(element: &Element, background: &str) -> String {
        Self::export_element_with_files(element, background, &BinaryFiles::new())
    }

    pub fn export_element_with_files(
        element: &Element,
        background: &str,
        files: &BinaryFiles,
    ) -> String {
        let b = element_bounds(element);
        let padding = DEFAULT_EXPORT_PADDING;
        let width = b.width() + padding * 2.0;
        let height = b.height() + padding * 2.0;
        let ox = b.min_x - padding;
        let oy = b.min_y - padding;

        let mut svg = String::new();
        let _ = write!(
            svg,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{:.1}\" height=\"{:.1}\" viewBox=\"{:.1} {:.1} {:.1} {:.1}\">",
            width, height, ox, oy, width, height
        );
        if !crate::core::color::is_transparent(background) {
            let _ = write!(
                svg,
                "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" fill=\"{}\"/>",
                ox, oy, width, height, escape_xml(background)
            );
        }
        for d in render_element(element) {
            write_drawable(&mut svg, &d, files, false);
        }
        svg.push_str("</svg>");
        svg
    }
}

// quiet.md: use the original image metadata for crop and reflection. Rotation
// is supplied by the same outer group as every other scene element.
fn write_transformed_image(svg: &mut String, image: &crate::core::element::ImageElement, files: &BinaryFiles) {
    let Some(data) = image.file_id.as_deref().and_then(|id| files.get(id)) else { return };
    let b = &image.base;
    let cx = b.x + b.width / 2.0;
    let cy = b.y + b.height / 2.0;
    let _ = write!(svg, "<g transform=\"translate({cx} {cy}) scale({} {}) translate({} {})\" opacity=\"{}\">", image.scale[0], image.scale[1], -cx, -cy, (b.opacity / 100.0).clamp(0.0, 1.0));
    if let Some(crop) = &image.crop {
        let _ = write!(svg, "<svg x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" viewBox=\"{} {} {} {}\" preserveAspectRatio=\"none\" overflow=\"hidden\"><image width=\"{}\" height=\"{}\" xlink:href=\"{}\"/></svg>",
            b.x, b.y, b.width, b.height, crop.x, crop.y, crop.width, crop.height, crop.natural_width, crop.natural_height, escape_xml(&data.data_url));
    } else {
        let _ = write!(svg, "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" xlink:href=\"{}\"/>", b.x, b.y, b.width, b.height, escape_xml(&data.data_url));
    }
    svg.push_str("</g>");
}

fn write_drawable(svg: &mut String, d: &Drawable, files: &BinaryFiles, dark_mode: bool) {
    if let Some(t) = &d.text {
        let color = rgba_attr(t.color.r, t.color.g, t.color.b, t.color.a * d.options.opacity / 100.0, dark_mode);

        let (anchor, anchor_x) = match t.text_align {
            crate::core::types::TextAlign::Left => ("start", t.x),
            crate::core::types::TextAlign::Center => ("middle", t.x + t.width / 2.0),
            crate::core::types::TextAlign::Right => ("end", t.x + t.width),
        };
        let fallback = match t.font_family {
            FontFamily::Cascadia | FontFamily::ComicShanns => "monospace",
            _ => "sans-serif",
        };

        let lines: Vec<&str> = t.text.split('\n').collect();
        let line_h = t.font_size * t.line_height;
        let total_h = line_h * lines.len() as f64;
        let block_top = match t.vertical_align {
            crate::core::types::VerticalAlign::Top => t.y,
            crate::core::types::VerticalAlign::Middle => t.y + (t.height - total_h) / 2.0,
            crate::core::types::VerticalAlign::Bottom => t.y + t.height - total_h,
        };
        let _ = write!(
            svg,
            "<text x=\"{:.2}\" y=\"{:.2}\" font-size=\"{:.2}\" font-family=\"{}, {}\" fill=\"{}\" text-anchor=\"{}\" dominant-baseline=\"middle\">",
            anchor_x,
            block_top + line_h / 2.0,
            t.font_size,
            t.font_family.name(),
            fallback,
            color,
            anchor
        );
        for (i, line) in lines.iter().enumerate() {
            let y = block_top + (i as f64 + 0.5) * line_h;
            let _ = write!(svg, "<tspan x=\"{anchor_x:.2}\" y=\"{y:.2}\">");
            for (part, han) in crate::fonts::han_runs(line) {
                if han {
                    let _ = write!(svg, "<tspan font-family=\"{}, {}, {fallback}\">{}</tspan>",
                        t.font_family.han_families().join(", "), t.font_family.name(), escape_xml(part));
                } else { svg.push_str(&escape_xml(part)); }
            }
            svg.push_str("</tspan>");
        }
        svg.push_str("</text>");
        return;
    }

    if let Some(img) = &d.image {
        if let Some(data) = img.file_id.as_deref().and_then(|id| files.get(id)) {
            let _ = write!(
                svg,
                "<image x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" preserveAspectRatio=\"none\" xlink:href=\"{}\" opacity=\"{:.3}\"/>",
                img.x,
                img.y,
                img.width,
                img.height,
                escape_xml(&data.data_url),
                (d.options.opacity / 100.0).clamp(0.0, 1.0)
            );
            return;
        }
        let _ = write!(
            svg,
            "<rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" fill=\"#d0d0d0\" stroke=\"#868e96\" stroke-width=\"1\"/>",
            img.x, img.y, img.width, img.height
        );
        let _ = write!(
            svg,
            "<text x=\"{:.2}\" y=\"{:.2}\" font-size=\"12\" fill=\"#495057\" text-anchor=\"middle\">image</text>",
            img.x + img.width / 2.0,
            img.y + img.height / 2.0
        );
        return;
    }

    if let Some(ink) = &d.ink {
        let path = ops_to_path(ink);
        let fill = rgba_attr(
            d.options.stroke_color.r,
            d.options.stroke_color.g,
            d.options.stroke_color.b,
            d.options.stroke_color.a * d.options.opacity / 100.0,
            dark_mode,
        );
        let _ = write!(
            svg,
            "<path d=\"{}\" fill=\"{}\" stroke=\"none\" fill-rule=\"nonzero\"/>",
            path, fill
        );
        return;
    }

    // Solid fills are painted from the element's outline rather than from the rough
    // stroke sets: filling the stroked path would shut out the double-drawn outline
    // and drop the background colour entirely.
    if d.options.fill_style == FillStyle::Solid
        && let (Some(fill_path), Some(c)) = (&d.fill_path, d.options.fill_color)
    {
        let path = ops_to_path(fill_path);
        let _ = write!(
            svg,
            "<path d=\"{}\" fill=\"{}\" stroke=\"none\"/>",
            path,
            rgba_attr(c.r, c.g, c.b, c.a * d.options.opacity / 100.0, dark_mode)
        );
    }

    for (i, set) in d.sets.iter().enumerate().rev() {
        let path = ops_to_path(set);
        let color = if i == 0 { d.options.stroke_color } else { d.options.fill_color.unwrap_or(d.options.stroke_color) };
        let _ = write!(
            svg,
            "<path d=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{:.2}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
            path,
            rgba_attr(
                color.r, color.g, color.b, color.a * d.options.opacity / 100.0, dark_mode,
            ),
            d.options.stroke_width
        );
    }
}

fn rgba_attr(r: f64, g: f64, b: f64, a: f64, dark_mode: bool) -> String {
    let channels = ((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8);
    let (r, g, b) = if dark_mode {
        dark_mode_color(channels.0, channels.1, channels.2)
    } else {
        channels
    };
    format!("rgba({},{},{},{})", r, g, b, a)
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub(crate) fn ops_to_path(ops: &[Op]) -> String {
    let mut path = String::new();
    for op in ops {
        match op {
            Op::MoveTo(x, y) => {
                let _ = write!(path, "M{:.2} {:.2} ", x, y);
            }
            Op::LineTo(x, y) => {
                let _ = write!(path, "L{:.2} {:.2} ", x, y);
            }
            Op::QuadraticTo(cx, cy, x, y) => {
                let _ = write!(path, "Q{:.2} {:.2} {:.2} {:.2} ", cx, cy, x, y);
            }
            Op::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                let _ = write!(
                    path,
                    "C{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} ",
                    c1x, c1y, c2x, c2y, x, y
                );
            }
            Op::Close => path.push('Z'),
        }
    }
    path.trim_end().to_string()
}
