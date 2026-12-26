//! The layout of the grid, and what is painted on photos.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Vec2, pos2, vec2};
use lumenark_core::{ColorLabel, MissingCodec};

/// Space between photos in the grid.
const GAP: f32 = 8.0;

/// Height of the line below a photo.
pub(crate) const FOOTER: f32 = 24.0;

pub(crate) const REJECT_COLOR: Color32 = Color32::from_rgb(225, 75, 75);

/// Where the photos of a grid are.
pub(crate) struct GridLayout {
    pub columns: usize,
    count: usize,
    cell: Vec2,
}

impl GridLayout {
    pub fn new(width: f32, cell_width: f32, count: usize) -> Self {
        Self {
            columns: ((width + GAP) / (cell_width + GAP)).max(1.0) as usize,
            count,
            cell: vec2(cell_width, cell_width * 0.75 + FOOTER),
        }
    }

    pub fn height(&self) -> f32 {
        self.count.div_ceil(self.columns) as f32 * (self.cell.y + GAP)
    }

    pub fn rect(&self, origin: egui::Pos2, index: usize) -> Rect {
        let (row, column) = (index / self.columns, index % self.columns);
        let position = vec2(column as f32, row as f32) * (self.cell + Vec2::splat(GAP));
        Rect::from_min_size(origin + position, self.cell)
    }

    /// The photos in the visible rows.
    pub fn shown(&self, viewport: Rect) -> std::ops::Range<usize> {
        let row = |y: f32| (y / (self.cell.y + GAP)).max(0.0);
        let first = row(viewport.top()) as usize * self.columns;
        let last = row(viewport.bottom()).ceil() as usize * self.columns;
        first..last.min(self.count)
    }
}

/// Paint a photo as large as it fits.
pub(crate) fn paint_texture(
    painter: &egui::Painter,
    texture: &egui::TextureHandle,
    area: Rect,
    tint: Color32,
) {
    let size = texture.resolution_vec2();
    let scale = (area.width() / size.x).min(area.height() / size.y);
    let photo = Rect::from_center_size(area.center(), size * scale);
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    painter.image(texture.id(), photo, whole, tint);
}

pub(crate) fn paint_no_preview(painter: &egui::Painter, area: Rect, color: Color32) {
    let font = FontId::proportional(12.0);
    painter.text(
        area.center(),
        Align2::CENTER_CENTER,
        "No preview",
        font,
        color,
    );
}

/// Paint the sign that the codec of a photo is missing: a puzzle piece with the name of the
/// format, and the recovery hint on hover. `id` separates the hover from the photo around it.
pub(crate) fn paint_missing_codec(
    ui: &egui::Ui,
    painter: &egui::Painter,
    area: Rect,
    color: Color32,
    id: egui::Id,
    missing: &MissingCodec,
) {
    let center = area.center();
    let side = (area.width().min(area.height()) * 0.3).clamp(16.0, 42.0);
    let knob = side * 0.22;
    // The piece sits above the middle, so that the name of the format fits below it.
    let body = Rect::from_center_size(center - vec2(0.0, side * 0.2), Vec2::splat(side * 0.72));
    painter.rect_filled(body, side * 0.1, color);
    // A puzzle piece has a knob on one side and a socket on another.
    painter.circle_filled(pos2(body.center().x, body.top()), knob, color);
    let stroke = egui::Stroke::new((side * 0.07).max(1.0), color);
    painter.circle_stroke(pos2(body.right(), body.center().y), knob, stroke);
    let font = FontId::proportional(12.0);
    let label = missing.format.as_str().to_uppercase();
    let text = painter.text(
        pos2(center.x, body.bottom() + knob + 2.0),
        Align2::CENTER_TOP,
        label,
        font,
        color,
    );
    let icon = Rect::from_min_max(
        pos2(body.left() - knob, body.top() - knob),
        pos2(body.right() + knob, body.bottom()),
    );
    ui.interact(icon.union(text), id, egui::Sense::hover())
        .on_hover_text(&missing.hint);
}

/// Paint the sign for playing on top of the picture of a video, or instead of it.
pub(crate) fn paint_video(painter: &egui::Painter, area: Rect, color: Color32) {
    let center = area.center();
    let radius = (area.width().min(area.height()) * 0.2).clamp(6.0, 26.0);
    let stroke = egui::Stroke::new((radius / 12.0).max(1.0), color);
    painter.circle(center, radius, Color32::from_black_alpha(130), stroke);
    let corner = |x, y| center + vec2(x, y) * radius;
    // Its middle is a third of the way from the left, so it looks centered.
    let sign = vec![corner(-0.3, -0.5), corner(0.6, 0.0), corner(-0.3, 0.5)];
    painter.add(egui::Shape::convex_polygon(sign, color, egui::Stroke::NONE));
}

/// Paint a short text on top of a photo.
pub(crate) fn paint_badge(
    painter: &egui::Painter,
    position: egui::Pos2,
    align: Align2,
    text: &str,
    color: Color32,
) -> Rect {
    let galley = painter.layout_no_wrap(text.into(), FontId::proportional(12.0), color);
    let badge = align.anchor_size(position, galley.size() + vec2(8.0, 4.0));
    painter.rect_filled(badge, 3.0, Color32::from_black_alpha(190));
    painter.galley(badge.min + vec2(4.0, 2.0), galley, color);
    badge
}

/// Show on top of a photo that it is a RAW and a JPEG file.
pub(crate) fn paint_pair_badge(painter: &egui::Painter, area: Rect) {
    let (corner, align) = (area.left_bottom(), Align2::LEFT_BOTTOM);
    paint_badge(painter, corner, align, "RAW+JPEG", Color32::WHITE);
}

pub(crate) fn label_color(label: ColorLabel) -> Color32 {
    match label {
        ColorLabel::Red => Color32::from_rgb(225, 75, 75),
        ColorLabel::Orange => Color32::from_rgb(240, 145, 50),
        ColorLabel::Yellow => Color32::from_rgb(230, 200, 60),
        ColorLabel::Green => Color32::from_rgb(80, 180, 95),
        ColorLabel::Blue => Color32::from_rgb(75, 130, 225),
        ColorLabel::Purple => Color32::from_rgb(145, 95, 215),
        ColorLabel::Magenta => Color32::from_rgb(215, 85, 175),
    }
}
