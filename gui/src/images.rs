//! Images in records: fetched when they first scroll into view, shown as thumbnails, and
//! enlarged in a lightbox on click, where they zoom (see `zoom`).

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, Frame, Id, Image, Key, KeyboardShortcut, Modifiers, Pos2, Rect,
    RichText, Sense, Stroke, Ui, UiBuilder, Vec2, load::Bytes, vec2,
};
use egui_phosphor::regular as icon;
use sessift::model::RecordView;

use crate::service::{ImageKey, Service};
use crate::zoom::{self, Zoom};

pub const THUMB: Vec2 = vec2(360.0, 220.0);

pub enum ImageState {
    Loading,
    Ready {
        uri: String,
        bytes: Bytes,
        ext: &'static str,
    },
    Failed(String),
}

#[derive(Default)]
pub struct Images {
    states: HashMap<ImageKey, ImageState>,
    pub lightbox: Option<ImageKey>,
    /// How the enlarged image is zoomed, and which image that is: another starts fitted.
    zoom: (Option<ImageKey>, Zoom),
}

/// ⌘+ (also ⌘=, as browsers take it), ⌘- and ⌘0 zoom the enlarged image instead of the window.
const ZOOM_IN: [KeyboardShortcut; 2] = [
    KeyboardShortcut::new(Modifiers::COMMAND, Key::Plus),
    KeyboardShortcut::new(Modifiers::COMMAND, Key::Equals),
];
const ZOOM_OUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Minus);
const ZOOM_FIT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Num0);

/// Where the record's images come from.
pub struct Owner<'a> {
    pub machine: &'a str,
    pub session_id: &'a str,
}

impl Images {
    pub fn arrived(&mut self, key: ImageKey, result: Result<(String, Vec<u8>), String>) {
        let state = match result {
            Ok((media_type, bytes)) => {
                let ext = match media_type.as_str() {
                    "image/jpeg" | "image/jpg" => "jpg",
                    "image/gif" => "gif",
                    "image/webp" => "webp",
                    _ => "png",
                };
                let uri = format!(
                    "bytes://{}/{}/{}.{ext}",
                    key.machine, key.record_id, key.index
                );
                ImageState::Ready {
                    uri,
                    bytes: Bytes::Shared(Arc::from(bytes)),
                    ext,
                }
            }
            Err(err) => ImageState::Failed(err),
        };
        self.states.insert(key, state);
    }

    /// Some image that has arrived (development screenshots).
    pub fn first_ready(&self) -> Option<ImageKey> {
        let mut ready: Vec<&ImageKey> = self
            .states
            .iter()
            .filter(|(_, s)| matches!(s, ImageState::Ready { .. }))
            .map(|(k, _)| k)
            .collect();
        ready.sort_by(|a, b| (&a.record_id, a.index).cmp(&(&b.record_id, b.index)));
        ready.first().map(|k| (*k).clone())
    }

    fn key(owner: &Owner, record: &RecordView, index: usize) -> ImageKey {
        ImageKey {
            machine: owner.machine.to_string(),
            session_id: owner.session_id.to_string(),
            record_id: record.record_id.clone(),
            index: index as u32,
        }
    }

    /// The image's state, asking for it the first time.
    pub fn want(&mut self, service: &Service, key: &ImageKey) -> &mut ImageState {
        self.states.entry(key.clone()).or_insert_with(|| {
            service.image(key.clone());
            ImageState::Loading
        })
    }

    /// The record's images as a row of thumbnails, fetching those not asked for yet.
    pub fn thumbnails(
        &mut self,
        ui: &mut Ui,
        service: &Service,
        owner: &Owner,
        record: &RecordView,
    ) {
        self.gallery(ui, service, owner, &[record], usize::MAX);
    }

    /// The images of several records in one wrapping row, at most `limit` of them. Says
    /// whether the "more" link under a cut row was clicked.
    pub fn gallery(
        &mut self,
        ui: &mut Ui,
        service: &Service,
        owner: &Owner,
        records: &[&RecordView],
        limit: usize,
    ) -> bool {
        let all: Vec<(&RecordView, usize)> = records
            .iter()
            .flat_map(|r| (0..r.images.len()).map(move |i| (*r, i)))
            .collect();
        if all.is_empty() {
            return false;
        }
        let mut more = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for &(record, index) in all.iter().take(limit) {
                let info = &record.images[index];
                let key = Self::key(owner, record, index);
                match self.want(service, &key) {
                    ImageState::Loading => {
                        placeholder(ui, &format!("图片加载中 · {}", human_bytes(info.bytes)));
                    }
                    ImageState::Failed(err) => {
                        placeholder(ui, &format!("图片读取失败：{err}"));
                    }
                    ImageState::Ready { uri, bytes, .. } => {
                        let image = Image::from_bytes(uri.clone(), bytes.clone())
                            .max_size(THUMB)
                            .fit_to_original_size(1.0 / ui.pixels_per_point())
                            .corner_radius(6)
                            .sense(Sense::click());
                        let response = ui.add(image);
                        ui.painter().rect_stroke(
                            response.rect,
                            CornerRadius::same(6),
                            Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
                            egui::StrokeKind::Outside,
                        );
                        if response
                            .on_hover_cursor(egui::CursorIcon::ZoomIn)
                            .on_hover_text("点击放大")
                            .clicked()
                        {
                            self.lightbox = Some(key);
                        }
                    }
                }
            }
            if all.len() > limit {
                more = ui.link(format!("还有 {} 张", all.len() - limit)).clicked();
            }
        });
        more
    }

    /// The enlarged image over everything, when one is open. `position` is which of the
    /// session's images it is (from 1) and how many there are; says how far the arrow
    /// buttons under it asked to step.
    pub fn lightbox(
        &mut self,
        ctx: &egui::Context,
        service: &Service,
        position: Option<(usize, usize)>,
    ) -> isize {
        let Some(key) = self.lightbox.clone() else {
            return 0;
        };
        // An image stepped to may not have arrived yet.
        let (ready, notice) = match self.want(service, &key) {
            ImageState::Ready { uri, bytes, ext } => {
                (Some((uri.clone(), bytes.clone(), *ext)), None)
            }
            ImageState::Loading => (None, Some(("图片加载中…".to_string(), true))),
            ImageState::Failed(err) => (None, Some((format!("图片读取失败：{err}"), false))),
        };
        let screen = ctx.content_rect();
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Space));
        if self.zoom.0.as_ref() != Some(&key) {
            self.zoom = (Some(key.clone()), Zoom::default());
        }
        let mut view = self.zoom.1;
        // The picture's room never changes size with the zoom, so the view stays put.
        let room = screen.size() - vec2(80.0, 140.0);
        // Its actual size, and the room's place on the screen, once the picture has loaded.
        let mut geometry: Option<(Vec2, Rect)> = None;
        // Like Quick Look: the picture over a dimmed window, controls in a dark bar under it.
        let modal = egui::Modal::new(Id::new("lightbox"))
            .backdrop_color(Color32::from_black_alpha(170))
            .frame(Frame::NONE)
            .show(ctx, |ui| match (&ready, &notice) {
                (Some((uri, bytes, _)), _) => {
                    let image = Image::from_bytes(uri.clone(), bytes.clone()).corner_radius(8);
                    let (rect, response) = ui.allocate_exact_size(room, Sense::click_and_drag());
                    let ppp = ui.pixels_per_point();
                    let Some(actual) = image
                        .load_for_size(ui.ctx(), room)
                        .ok()
                        .and_then(|t| t.size())
                        .map(|px| px / ppp)
                    else {
                        return response.clicked();
                    };
                    geometry = Some((actual, rect));
                    view_input(ui, &response, &mut view, actual, rect);
                    let (size, offset) = view.shown(actual, room);
                    let picture = Rect::from_center_size(rect.center() + offset, size);
                    let mut clipped = ui.new_child(UiBuilder::new().max_rect(rect));
                    clipped.set_clip_rect(rect.intersect(ui.clip_rect()));
                    image.paint_at(&clipped, picture);
                    // A click beside the picture closes it, as one on the backdrop does; one
                    // on it is half of a double click.
                    response.clicked()
                        && response
                            .interact_pointer_pos()
                            .is_some_and(|p| !picture.contains(p))
                }
                (None, Some((text, loading))) => {
                    lightbox_notice(ui, text, *loading);
                    false
                }
                (None, None) => false,
            });
        // The controls float under the picture, in a dark bar of their own.
        let mut opened = false;
        let mut step = 0;
        egui::Area::new(Id::new("lightbox-bar"))
            .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -28.0))
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(BAR)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let white = Color32::from_gray(235);
                            let button = |text: String| {
                                egui::Button::new(RichText::new(text).color(white)).frame(false)
                            };
                            if let Some((actual, rect)) = geometry {
                                zoom_buttons(ui, &mut view, actual, rect.size());
                                ui.add_space(6.0);
                            }
                            if let Some((at, total)) = position.filter(|&(_, total)| total > 1) {
                                if ui
                                    .add_enabled(at > 1, button(icon::CARET_LEFT.to_string()))
                                    .on_hover_text("上一张（↑ 或 ←）")
                                    .clicked()
                                {
                                    step = -1;
                                }
                                ui.label(RichText::new(format!("{at} / {total}")).color(white));
                                if ui
                                    .add_enabled(at < total, button(icon::CARET_RIGHT.to_string()))
                                    .on_hover_text("下一张（↓ 或 →）")
                                    .clicked()
                                {
                                    step = 1;
                                }
                                ui.add_space(6.0);
                            }
                            if let Some((_, bytes, ext)) = &ready
                                && ui
                                    .add(button(format!("{}  用预览打开", icon::ARROW_SQUARE_OUT)))
                                    .clicked()
                            {
                                open_in_preview(&key, bytes, ext);
                                opened = true;
                            }
                            if ui
                                .add(button(format!("{}  关闭", icon::X)))
                                .on_hover_text("Esc 或空格")
                                .clicked()
                            {
                                close = true;
                            }
                        });
                    });
            });
        self.zoom.1 = view;
        // A click on the bar is outside the picture, but must not count as one on the
        // backdrop unless it closed the view.
        if opened || step != 0 {
            return step;
        }
        if close || modal.inner || modal.should_close() {
            self.lightbox = None;
        }
        0
    }
}

/// Zoom and pan the enlarged image as the pointer, the trackpad and the keys ask.
fn view_input(ui: &Ui, response: &egui::Response, view: &mut Zoom, actual: Vec2, rect: Rect) {
    let room = rect.size();
    let anchor = |p: Option<Pos2>| {
        p.filter(|p| rect.contains(*p))
            .map_or(Vec2::ZERO, |p| p - rect.center())
    };
    let (pinch, pointer) = ui.input(|i| (i.zoom_delta(), i.pointer.hover_pos()));
    if pinch != 1.0 {
        view.zoom_by(pinch, anchor(pointer), actual, room);
    }
    let keys = ui.input_mut(|i| {
        let zoom_in = ZOOM_IN.iter().any(|k| i.consume_shortcut(k));
        (
            zoom_in,
            i.consume_shortcut(&ZOOM_OUT),
            i.consume_shortcut(&ZOOM_FIT),
        )
    });
    match keys {
        (true, _, _) => view.zoom_by(zoom::STEP, Vec2::ZERO, actual, room),
        (_, true, _) => view.zoom_by(1.0 / zoom::STEP, Vec2::ZERO, actual, room),
        (_, _, true) => *view = Zoom::default(),
        _ => {}
    }
    if response.double_clicked() {
        view.toggle(anchor(response.interact_pointer_pos()), actual, room);
    }
    if response.dragged() {
        view.pan(response.drag_delta(), actual, room);
    }
    if view.pannable(actual, room) {
        let scroll = ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta));
        view.pan(scroll, actual, room);
        response.clone().on_hover_cursor(if response.dragged() {
            egui::CursorIcon::Grabbing
        } else {
            egui::CursorIcon::Grab
        });
    }
}

/// − 100% + in the bar: the scale, and buttons to change it. The scale goes back to fitted.
fn zoom_buttons(ui: &mut Ui, view: &mut Zoom, actual: Vec2, room: Vec2) {
    let white = Color32::from_gray(235);
    let button = |text: String| egui::Button::new(RichText::new(text).color(white)).frame(false);
    if ui
        .add_enabled(
            view.can_zoom_out(),
            button(icon::MAGNIFYING_GLASS_MINUS.to_string()),
        )
        .on_hover_text("缩小（⌘-）")
        .clicked()
    {
        view.zoom_by(1.0 / zoom::STEP, Vec2::ZERO, actual, room);
    }
    let percent = format!("{:.0}%", view.scale(actual, room) * 100.0);
    let hint = if view.fitted() {
        "适合窗口：双击图片放大，也可以双指捏合、⌘ 加滚轮、⌘+"
    } else {
        "点按回到适合窗口（⌘0），拖动或滚动查看别处"
    };
    // Wide enough for "800%", so the buttons beside it stay put as it changes.
    let label = ui.add_sized(vec2(40.0, ui.spacing().interact_size.y), button(percent));
    if label.on_hover_text(hint).clicked() {
        *view = Zoom::default();
    }
    if ui
        .add_enabled(
            view.can_zoom_in(actual, room),
            button(icon::MAGNIFYING_GLASS_PLUS.to_string()),
        )
        .on_hover_text("放大（⌘+）")
        .clicked()
    {
        view.zoom_by(zoom::STEP, Vec2::ZERO, actual, room);
    }
}

/// The dark bar under the enlarged image, and the panel in its place while there is none.
const BAR: Color32 = Color32::from_rgba_unmultiplied_const(36, 36, 38, 235);

/// In place of an enlarged image that is loading or failed to load.
fn lightbox_notice(ui: &mut Ui, text: &str, loading: bool) {
    let white = Color32::from_gray(235);
    let (rect, _) = ui.allocate_exact_size(THUMB, Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(8), BAR);
    let galley = painter.layout(
        text.to_string(),
        egui::FontId::proportional(13.0),
        white,
        rect.width() - 40.0,
    );
    let mut center = rect.center();
    if loading {
        let spinner = egui::Rect::from_center_size(center - vec2(0.0, 16.0), vec2(20.0, 20.0));
        egui::Spinner::new().color(white).paint_at(ui, spinner);
        center.y += 14.0;
    }
    painter.galley(center - galley.size() / 2.0, galley, white);
}

fn placeholder(ui: &mut Ui, text: &str) {
    Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(220.0);
            ui.set_min_height(44.0);
            ui.add(
                egui::Label::new(
                    RichText::new(format!("{}  {text}", icon::IMAGE))
                        .size(11.0)
                        .weak(),
                )
                .wrap(),
            );
        });
}

/// Write the image to a temporary file and hand it to the system viewer, for zooming and
/// saving.
fn open_in_preview(key: &ImageKey, bytes: &Bytes, ext: &str) {
    let dir = std::env::temp_dir().join("sessift-gui");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let safe: String = format!("{}-{}-{}", key.machine, key.record_id, key.index)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let path = dir.join(format!("{safe}.{ext}"));
    if std::fs::write(&path, bytes.as_ref()).is_ok() {
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let _ = std::process::Command::new(opener).arg(&path).spawn();
    }
}

pub fn human_bytes(n: u64) -> String {
    sessift::timefmt::human_bytes(n)
}
