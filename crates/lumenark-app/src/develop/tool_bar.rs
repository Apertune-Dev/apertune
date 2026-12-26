//! The bar with tools above the photo in the Develop module.

use eframe::egui::{
    self, Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2,
    pos2, vec2,
};

use crate::app::LumenarkApp;
use crate::develop::mask_tools::CanvasTool;
use crate::theme;
use lumenark_services::ImageSession;

const ICON: f32 = 18.0;
/// The bar shows names next to the icons if it is at least this wide.
const WIDTH_WITH_NAMES: f32 = 1630.0;

/// The edge of a plaster from the bottom left to the top right.
const PLASTER: [(f32, f32); 9] = [
    (11.5, 1.8),
    (13.8, 1.8),
    (16.2, 4.2),
    (16.2, 6.5),
    (6.5, 16.2),
    (4.2, 16.2),
    (1.8, 13.8),
    (1.8, 11.5),
    (11.5, 1.8),
];

/// The curve of the arrow for undoing.
const TURN: [(f32, f32); 7] = [
    (15.0, 5.0),
    (10.0, 3.0),
    (5.0, 5.0),
    (3.0, 9.0),
    (5.0, 13.0),
    (10.0, 15.0),
    (15.0, 13.0),
];

/// Also used for the tabs beside the photo.
#[derive(Clone, Copy)]
pub enum Icon {
    Move,
    Crop,
    Repair,
    Brush,
    Eraser,
    Linear,
    Radial,
    Brightness,
    Dropper,
    Subject,
    People,
    Sky,
    Before,
    Compare,
    Grid,
    Loupe,
    Copy,
    Paste,
    Mask,
    Focus,
    WholeWindow,
    SecondWindow,
    Hdr,
    Filmstrip,
    Undo,
    Redo,
    Color,
    Detail,
    Lens,
    Info,
    History,
}

impl LumenarkApp {
    /// Render the tools on the left and what to show on the right.
    pub(crate) fn ui_tool_bar(&mut self, ui: &mut egui::Ui) {
        let has_names = ui.available_width() >= WIDTH_WITH_NAMES;
        let command = ui.ctx().format_modifiers(egui::Modifiers::COMMAND);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.add_enabled_ui(self.session.is_some(), |ui| {
                self.ui_tools(ui, has_names, &command);
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.ui_view_buttons(ui, has_names);
            });
        });
    }

    fn ui_tools(&mut self, ui: &mut egui::Ui, has_names: bool, command: &str) {
        use crate::shortcuts::ShortcutAction;

        let shortcuts = self.settings.shortcuts.clone();
        // (tool, icon, name, help, optional shortcut action)
        let tools: [(CanvasTool, Icon, &str, &str, Option<ShortcutAction>); 8] = [
            (
                CanvasTool::None,
                Icon::Move,
                "Cursor",
                "Select layers and drag mask handles",
                Some(ShortcutAction::ToolCursor),
            ),
            (
                CanvasTool::Repair,
                Icon::Repair,
                "Repair",
                "Remove dust, blemishes, and thin lines",
                Some(ShortcutAction::ToolRepair),
            ),
            (
                CanvasTool::Brush,
                Icon::Brush,
                "Brush",
                "Paint the area that a layer changes",
                Some(ShortcutAction::ToolBrush),
            ),
            (
                CanvasTool::DrawLinear,
                Icon::Linear,
                "Linear",
                "Drag on the photo for a gradient from one side to another",
                None,
            ),
            (
                CanvasTool::DrawRadial,
                Icon::Radial,
                "Radial",
                "Drag on the photo for a round gradient",
                None,
            ),
            (
                CanvasTool::PickLuminance,
                Icon::Brightness,
                "Brightness",
                "Click on the photo to select everything with that brightness",
                None,
            ),
            (
                CanvasTool::PickRangeColor,
                Icon::Dropper,
                "Color",
                "Click on the photo to select everything with that color",
                None,
            ),
            (
                CanvasTool::DrawSubject,
                Icon::Subject,
                "Subject",
                "Draw a box around something to select it",
                None,
            ),
        ];
        for (index, (tool, icon, name, help, action)) in tools.into_iter().enumerate() {
            // Tools for the whole photo, then those for layers.
            if index == 2 {
                ui.separator();
            }
            let mut help = help.to_string();
            if let Some(action) = action {
                help = shortcuts.hint(&help, action);
            }
            if index >= 2 {
                help += &format!(
                    ".\nAdds to the mask of the selected layer. If the background is \
                     selected, it creates a layer ({command}+Z removes it)."
                );
            }
            let is_active = self.mask_tools.tool == tool;
            let name = (icon, name);
            if tool_button(ui, name, is_active, has_names)
                .on_hover_text(help)
                .clicked()
            {
                let next = if is_active { CanvasTool::None } else { tool };
                self.choose_tool(next);
            }
        }

        let is_searching = self.sky_search.is_some();
        let help = format!(
            "Select the sky, without its reflections.\nAdds to the mask of the selected layer. If \
             the background is selected, it creates a layer ({command}+Z removes it)."
        );
        if tool_button(ui, (Icon::Sky, "Sky"), is_searching, has_names)
            .on_hover_text(help)
            .clicked()
        {
            self.select_sky(ui.ctx());
        }
        let help = format!(
            "Find people, and select their hair, skin, eyes, or other parts.\nAdds to the mask of \
             the selected layer. If the background is selected, it creates a layer ({command}+Z \
             removes it)."
        );
        let button = tool_button(ui, (Icon::People, "People"), false, has_names);
        egui::Popup::menu(&button).show(|ui| self.ui_people_menu(ui));
        button.on_hover_text(help);

        // Undo and redo, separated from the tools.
        ui.separator();
        let session = self.session.as_ref();
        let can_undo = session.is_some_and(ImageSession::can_undo);
        let can_redo = session.is_some_and(ImageSession::can_redo);
        ui.add_enabled_ui(can_undo, |ui| {
            let hint = shortcuts.hint("Undo", ShortcutAction::Undo);
            if tool_button(ui, (Icon::Undo, "Undo"), false, has_names)
                .on_hover_text(hint)
                .clicked()
            {
                self.travel(ImageSession::undo);
            }
        });
        ui.add_enabled_ui(can_redo, |ui| {
            let hint = shortcuts.hint("Redo", ShortcutAction::Redo);
            if tool_button(ui, (Icon::Redo, "Redo"), false, has_names)
                .on_hover_text(hint)
                .clicked()
            {
                self.travel(ImageSession::redo);
            }
        });
        ui.separator();
        self.ui_copy_buttons(ui, has_names);
    }

    /// From right to left.
    fn ui_view_buttons(&mut self, ui: &mut egui::Ui, has_names: bool) {
        use crate::shortcuts::ShortcutAction;

        let is_shown = self.settings.show_filmstrip;
        let shortcuts = self.settings.shortcuts.clone();
        let hint = "Show the photos of the library below";
        let hint = shortcuts.hint(hint, ShortcutAction::ToggleFilmstrip);
        if tool_button(ui, (Icon::Filmstrip, "Filmstrip"), is_shown, has_names)
            .on_hover_text(hint)
            .clicked()
        {
            self.settings.show_filmstrip = !is_shown;
        }
        self.ui_second_window_button(ui, has_names);
        self.ui_hdr_button(ui, has_names);
        self.ui_focus_mode_button(ui, has_names);
        self.ui_focus_points_button(ui, has_names);
        ui.add_enabled_ui(self.session.is_some(), |ui| {
            let is_shown = self.mask_tools.show_mask;
            let hint = "Color the mask of the selected layer red";
            let hint = shortcuts.hint(hint, ShortcutAction::ToggleMaskOverlay);
            if tool_button(ui, (Icon::Mask, "Mask"), is_shown, has_names)
                .on_hover_text(format!(
                    "{hint}.\n\
                     Layers without any changes always show it."
                ))
                .clicked()
            {
                self.mask_tools.show_mask = !is_shown;
            }
            let hint = "Show the photo without edits";
            let hint = shortcuts.hint(hint, ShortcutAction::ShowBefore);
            if tool_button(ui, (Icon::Before, "Before"), self.show_before, has_names)
                .on_hover_text(hint)
                .clicked()
            {
                self.toggle_before();
            }
            let hint = "Split view: unedited left, edited right. Drag the divider";
            let hint = shortcuts.hint(hint, ShortcutAction::ToggleCompare);
            let comparing = self.canvas.compare_position.is_some();
            if tool_button(ui, (Icon::Compare, "Compare"), comparing, has_names)
                .on_hover_text(hint)
                .clicked()
            {
                self.toggle_compare();
            }
        });

        ui.add_enabled_ui(self.session.is_some(), |ui| {
            if ui
                .button("Export…")
                .on_hover_text("Queue the open photo for export")
                .clicked()
                && let Some(session) = &self.session
            {
                let id = session.image_ref().id;
                self.queue_export(vec![id], None);
            }
        });
    }
}

/// A button with an icon, and its name if there is room for it.
pub(crate) fn tool_button(
    ui: &mut egui::Ui,
    (icon, name): (Icon, &str),
    is_active: bool,
    has_name: bool,
) -> egui::Response {
    let font = FontId::proportional(13.0);
    let color = if is_active {
        ui.visuals().selection.stroke.color
    } else {
        ui.visuals().text_color()
    };
    let text = ui.painter().layout_no_wrap(name.into(), font, color);
    let text_width = if has_name { text.size().x + 5.0 } else { 0.0 };
    let height = theme::sized(ui.ctx(), 28.0, 24.0);
    let size = vec2(ICON + 12.0 + text_width, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), is_active, name)
    });

    let visuals = ui.visuals();
    if is_active {
        ui.painter()
            .rect_filled(rect, 4.0, visuals.selection.bg_fill);
    } else if response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect, 4.0, visuals.widgets.hovered.weak_bg_fill);
    }
    let place = Rect::from_center_size(
        pos2(rect.left() + 6.0 + ICON / 2.0, rect.center().y),
        Vec2::splat(ICON),
    );
    icon.paint(ui.painter(), place, color);
    if has_name {
        let position = pos2(place.right() + 5.0, rect.center().y);
        let position = Align2::LEFT_CENTER.anchor_size(position, text.size()).min;
        ui.painter().galley(position, text, color);
    }
    response
}

impl Icon {
    /// Paint with lines on a grid of 18 points.
    pub fn paint(self, painter: &Painter, rect: Rect, color: Color32) {
        let stroke = Stroke::new(1.5_f32, color);
        let at = |x: f32, y: f32| rect.min + vec2(x, y) * (rect.width() / 18.0);
        let line = |points: &[(f32, f32)]| {
            let points: Vec<Pos2> = points.iter().map(|(x, y)| at(*x, *y)).collect();
            painter.add(Shape::line(points, stroke));
        };
        match self {
            Self::Move => {
                // Cursor arrow pointer.
                let arrow = [
                    (3.0, 1.5),
                    (3.0, 14.0),
                    (7.0, 10.5),
                    (10.0, 16.5),
                    (12.5, 15.5),
                    (9.5, 9.5),
                    (15.0, 9.0),
                ];
                let arrow = arrow.map(|(x, y)| at(x, y)).to_vec();
                painter.add(Shape::convex_polygon(arrow, color, Stroke::NONE));
            }
            Self::Crop => {
                line(&[(4.5, 1.0), (4.5, 13.5), (17.0, 13.5)]);
                line(&[(1.0, 4.5), (13.5, 4.5), (13.5, 17.0)]);
            }
            Self::Repair => {
                line(&PLASTER);
                for (x, y) in [(9.0, 7.0), (11.0, 9.0), (7.0, 9.0), (9.0, 11.0)] {
                    painter.circle_filled(at(x, y), 0.9, color);
                }
            }
            Self::Brush => {
                line(&[(16.0, 2.0), (8.0, 10.0)]);
                let tip = [
                    (8.0, 9.0),
                    (10.0, 11.0),
                    (7.0, 15.5),
                    (2.0, 16.0),
                    (4.0, 11.5),
                ];
                let tip = tip.map(|(x, y)| at(x, y)).to_vec();
                painter.add(Shape::convex_polygon(tip, color, Stroke::NONE));
            }
            Self::Eraser => paint_eraser(painter, rect, stroke),
            Self::Linear => {
                for (y, alpha) in [(3.0, 1.0), (7.0, 0.7), (11.0, 0.4), (15.0, 0.2)] {
                    let stroke = Stroke::new(2.5_f32, color.gamma_multiply(alpha));
                    painter.line_segment([at(2.0, y), at(16.0, y)], stroke);
                }
            }
            Self::Radial => {
                painter.circle_stroke(at(9.0, 9.0), 7.5, stroke);
                painter.circle_filled(at(9.0, 9.0), 3.0, color);
            }
            Self::Brightness => {
                painter.circle_stroke(at(9.0, 9.0), 3.5, stroke);
                for step in 0..8 {
                    let direction = Vec2::angled(step as f32 * std::f32::consts::FRAC_PI_4);
                    let center = at(9.0, 9.0);
                    painter
                        .line_segment([center + direction * 6.0, center + direction * 8.0], stroke);
                }
            }
            Self::Dropper => {
                line(&[
                    (10.5, 5.5),
                    (3.5, 12.5),
                    (2.5, 15.5),
                    (5.5, 14.5),
                    (12.5, 7.5),
                ]);
                line(&[(8.5, 3.5), (14.5, 9.5)]);
                let bulb = [(10.8, 5.2), (13.5, 2.0), (16.0, 4.5), (12.8, 7.2)];
                let bulb = bulb.map(|(x, y)| at(x, y)).to_vec();
                painter.add(Shape::convex_polygon(bulb, color, Stroke::NONE));
            }
            Self::Subject => paint_subject(painter, rect, stroke),
            Self::People => paint_people(painter, rect, stroke),
            Self::Sky => paint_sky(painter, rect, stroke),
            Self::Before => {
                let frame = Rect::from_min_max(at(1.5, 3.0), at(16.5, 15.0));
                let left = Rect::from_min_max(frame.min, at(9.0, 15.0));
                painter.rect_filled(left, 0.0, color.gamma_multiply(0.5));
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                line(&[(9.0, 1.0), (9.0, 17.0)]);
            }
            Self::Compare
            | Self::Grid
            | Self::Copy
            | Self::Paste
            | Self::Loupe
            | Self::SecondWindow
            | Self::Filmstrip => self.paint_windows(painter, rect, color),
            Self::Mask => {
                let frame = Rect::from_min_max(at(1.5, 3.0), at(16.5, 15.0));
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                painter.circle_filled(at(9.0, 9.0), 3.5, color);
            }
            Self::Focus => paint_focus(painter, rect, stroke),
            Self::WholeWindow => paint_arrows(painter, rect, stroke),
            Self::Hdr => paint_hdr(painter, rect, color),
            Self::Color => {
                for (x, y, alpha) in [(9.0, 6.0, 0.9), (5.8, 11.5, 0.55), (12.2, 11.5, 0.3)] {
                    painter.circle_filled(at(x, y), 4.5, color.gamma_multiply(alpha));
                    painter.circle_stroke(at(x, y), 4.5, Stroke::new(1.0_f32, color));
                }
            }
            Self::Detail => {
                // A triangle that is blurred on the left and sharp on the right.
                line(&[(9.0, 2.5), (16.0, 15.0), (2.0, 15.0), (9.0, 2.5)]);
                let right = [(9.0, 2.5), (16.0, 15.0), (9.0, 15.0)].map(|(x, y)| at(x, y));
                painter.add(Shape::convex_polygon(right.into(), color, Stroke::NONE));
            }
            Self::Lens => {
                painter.circle_stroke(at(9.0, 9.0), 7.5, stroke);
                painter.circle_stroke(at(9.0, 9.0), 4.5, stroke);
                painter.circle_filled(at(7.5, 7.5), 1.3, color);
            }
            Self::Info => {
                painter.circle_stroke(at(9.0, 9.0), 7.5, stroke);
                painter.circle_filled(at(9.0, 5.5), 1.2, color);
                line(&[(9.0, 8.2), (9.0, 13.0)]);
            }
            Self::History => {
                // A clock: a circle with two hands, drawn as one polyline.
                painter.circle_stroke(at(9.0, 9.0), 7.5, stroke);
                line(&[(9.0, 4.5), (9.0, 9.0), (12.5, 10.5)]);
            }
            Self::Undo => {
                // Curved arrow pointing left.
                line(&TURN);
                line(&[(3.0, 9.0), (7.0, 6.0)]);
                line(&[(3.0, 9.0), (7.0, 12.0)]);
            }
            Self::Redo => {
                // Curved arrow pointing right.
                painter.add(Shape::line(
                    vec![
                        at(3.0, 5.0),
                        at(8.0, 3.0),
                        at(13.0, 5.0),
                        at(15.0, 9.0),
                        at(13.0, 13.0),
                        at(8.0, 15.0),
                        at(3.0, 13.0),
                    ],
                    stroke,
                ));
                line(&[(15.0, 9.0), (11.0, 6.0)]);
                line(&[(15.0, 9.0), (11.0, 12.0)]);
            }
        }
    }

    /// The icons for ways to show photos, and for copying.
    fn paint_windows(self, painter: &Painter, rect: Rect, color: Color32) {
        let stroke = Stroke::new(1.5_f32, color);
        let at = |x: f32, y: f32| rect.min + vec2(x, y) * (rect.width() / 18.0);
        let line = |points: &[(f32, f32)]| {
            let points: Vec<Pos2> = points.iter().map(|(x, y)| at(*x, *y)).collect();
            painter.add(Shape::line(points, stroke));
        };
        match self {
            Self::Compare => {
                // Two photos next to each other.
                for (left, right) in [(1.0, 8.0), (10.0, 17.0)] {
                    let photo = Rect::from_min_max(at(left, 4.0), at(right, 14.0));
                    painter.rect_stroke(photo, 1.0, stroke, StrokeKind::Middle);
                }
                line(&[(2.0, 12.0), (4.5, 8.0), (7.0, 12.0)]);
                line(&[(11.0, 12.0), (13.5, 8.0), (16.0, 12.0)]);
            }
            Self::Grid => {
                for (x, y) in [(2.0, 2.0), (10.0, 2.0), (2.0, 10.0), (10.0, 10.0)] {
                    let photo = Rect::from_min_size(at(x, y), vec2(6.0, 6.0));
                    painter.rect_filled(photo, 1.0, color);
                }
            }
            Self::Copy => {
                let back = Rect::from_min_max(at(2.0, 2.0), at(11.0, 12.0));
                painter.rect_stroke(back, 1.0, stroke, StrokeKind::Middle);
                let front = Rect::from_min_max(at(6.5, 6.0), at(16.0, 16.5));
                painter.rect_filled(front, 1.0, color);
            }
            Self::Paste => {
                // A clipboard with an arrow into the photo.
                let board = Rect::from_min_max(at(3.0, 3.0), at(15.0, 16.5));
                painter.rect_stroke(board, 1.0, stroke, StrokeKind::Middle);
                let clip = Rect::from_min_max(at(6.0, 1.0), at(12.0, 5.0));
                painter.rect_filled(clip, 1.0, color);
                line(&[(9.0, 7.0), (9.0, 13.5)]);
                line(&[(6.2, 10.8), (9.0, 13.5), (11.8, 10.8)]);
            }
            Self::Loupe => {
                painter.circle_stroke(at(7.5, 7.5), 5.0, stroke);
                painter.line_segment(
                    [at(11.2, 11.2), at(16.0, 16.0)],
                    Stroke::new(2.5_f32, color),
                );
            }
            Self::SecondWindow => {
                let back = Rect::from_min_max(at(5.5, 2.5), at(16.5, 11.0));
                painter.rect_stroke(back, 1.0, stroke, StrokeKind::Middle);
                let front = Rect::from_min_max(at(1.5, 7.5), at(10.5, 15.5));
                painter.rect_filled(front, 1.0, color);
            }
            Self::Filmstrip => {
                let frame = Rect::from_min_max(at(1.5, 3.0), at(16.5, 15.0));
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                for x in [4.0, 7.5, 11.0] {
                    let photo = Rect::from_min_size(at(x, 11.0), vec2(2.5, 2.5));
                    painter.rect_filled(photo, 0.0, color);
                }
            }
            _ => {}
        }
    }
}

/// A person with a frame around it.
fn paint_subject(painter: &Painter, rect: Rect, stroke: Stroke) {
    let at = |(x, y): (f32, f32)| rect.min + vec2(x, y) * (rect.width() / 18.0);
    let line = |points: &[(f32, f32)]| {
        let points = points.iter().copied().map(at).collect();
        painter.add(Shape::line(points, stroke));
    };
    painter.circle_stroke(at((9.0, 7.0)), 2.5, stroke);
    line(&[(4.5, 14.0), (6.0, 11.5), (12.0, 11.5), (13.5, 14.0)]);
    for (x, y) in [(1.5, 1.5), (16.5, 1.5), (1.5, 16.5), (16.5, 16.5)] {
        let inward = |side: f32| if side < 9.0 { 3.5 } else { -3.5 };
        line(&[(x + inward(x), y), (x, y), (x, y + inward(y))]);
    }
}

/// Two people next to each other.
fn paint_people(painter: &Painter, rect: Rect, stroke: Stroke) {
    let at = |(x, y): (f32, f32)| rect.min + vec2(x, y) * (rect.width() / 18.0);
    let line = |points: &[(f32, f32)]| {
        let points = points.iter().copied().map(at).collect();
        painter.add(Shape::line(points, stroke));
    };
    painter.circle_stroke(at((6.5, 5.5)), 3.0, stroke);
    line(&[(1.0, 15.5), (2.5, 11.5), (10.5, 11.5), (12.0, 15.5)]);
    line(&[
        (11.5, 3.0),
        (13.5, 3.5),
        (14.0, 5.5),
        (13.0, 7.5),
        (11.5, 8.0),
    ]);
    line(&[(13.5, 11.0), (15.5, 11.5), (17.0, 15.5)]);
}

/// A cloud above the horizon.
fn paint_sky(painter: &Painter, rect: Rect, stroke: Stroke) {
    let at = |(x, y): (f32, f32)| rect.min + vec2(x, y) * (rect.width() / 18.0);
    let line = |points: &[(f32, f32)]| {
        let points = points.iter().copied().map(at).collect();
        painter.add(Shape::line(points, stroke));
    };
    line(&[
        (4.5, 11.0),
        (2.5, 10.0),
        (2.5, 7.5),
        (5.0, 6.5),
        (6.0, 3.5),
        (9.0, 2.5),
        (11.5, 4.0),
        (12.0, 6.0),
        (14.5, 6.5),
        (15.5, 8.5),
        (14.5, 10.5),
        (13.0, 11.0),
        (4.5, 11.0),
    ]);
    line(&[(1.0, 15.0), (17.0, 15.0)]);
}

/// The corners of a photo with an area in the middle.
fn paint_focus(painter: &Painter, rect: Rect, stroke: Stroke) {
    let scale = rect.width() / 18.0;
    let center = rect.center();
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        let at = |across: f32, down: f32| center + vec2(x * across, y * down) * scale;
        painter.add(Shape::line(
            vec![at(4.0, 5.5), at(7.0, 5.5), at(7.0, 2.5)],
            stroke,
        ));
    }
    let area = Rect::from_center_size(center, Vec2::splat(4.5 * scale));
    painter.rect_stroke(area, 0.0, stroke, StrokeKind::Middle);
}

/// Letters, because there is no known sign for it.
fn paint_hdr(painter: &egui::Painter, rect: Rect, color: Color32) {
    let font = FontId::proportional(9.5);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "HDR",
        font,
        color,
    );
}

/// A block that is held at an angle above a line.
fn paint_eraser(painter: &Painter, rect: Rect, stroke: Stroke) {
    let lines: [&[(f32, f32)]; 3] = [
        &[
            (6.0, 15.5),
            (2.0, 11.5),
            (11.0, 2.5),
            (16.0, 7.5),
            (8.0, 15.5),
        ],
        &[(6.5, 7.0), (11.5, 12.0)],
        &[(5.0, 15.5), (16.0, 15.5)],
    ];
    for line in lines {
        let at = |(x, y): &(f32, f32)| rect.min + vec2(*x, *y) * (rect.width() / 18.0);
        let points = line.iter().map(at).collect();
        painter.add(Shape::line(points, stroke));
    }
}

/// Arrows into the corners.
fn paint_arrows(painter: &Painter, rect: Rect, stroke: Stroke) {
    let scale = rect.width() / 18.0;
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        let at = |across: f32, down: f32| rect.center() + vec2(x * across, y * down) * scale;
        let tip = vec![at(2.5, 6.0), at(7.0, 6.0), at(7.0, 1.5)];
        painter.add(Shape::line(tip, stroke));
        painter.line_segment([at(7.0, 6.0), at(2.5, 1.8)], stroke);
    }
}

/// The hamburger icon of the app menu: three bars on the same 18-point
/// grid as the painted icons, at twice the size so that it stays sharp
/// on high-DPI screens. White, tinted where it is drawn.
pub(crate) fn menu_icon_image() -> egui::ColorImage {
    const SIZE: usize = 36;
    let mut pixels = vec![egui::Color32::TRANSPARENT; SIZE * SIZE];
    for center_y in [9_usize, 18, 27] {
        for y in center_y - 1..center_y + 2 {
            for x in 5..31 {
                pixels[y * SIZE + x] = egui::Color32::WHITE;
            }
        }
    }
    egui::ColorImage::new([SIZE, SIZE], pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_icon_has_three_bars() {
        let image = menu_icon_image();
        assert_eq!(image.width(), 36);
        assert_eq!(image.height(), 36);
        let rgba = image.as_raw();
        let white = |x: usize, y: usize| {
            let at = (y * 36 + x) * 4;
            rgba[at..at + 4] == [255, 255, 255, 255]
        };
        // The middle of each bar is white, the gaps between are not.
        for y in [9, 18, 27] {
            assert!(white(18, y), "bar at y={y}");
        }
        for y in [13, 22] {
            assert!(!white(18, y), "gap at y={y}");
        }
        // And nothing outside the bars horizontally.
        assert!(!white(2, 9));
        assert!(!white(33, 9));
    }
}
