//! Images in records: fetched when they first scroll into view, shown as thumbnails, and
//! enlarged in a lightbox on click.

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, Frame, Id, Image, Key, RichText, Sense, Stroke, Ui, Vec2,
    load::Bytes, vec2,
};
use egui_phosphor::regular as icon;
use sessift::model::RecordView;

use crate::service::{ImageKey, Service};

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
}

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
        // Like Quick Look: the picture over a dimmed window, controls in a dark bar under it.
        let modal = egui::Modal::new(Id::new("lightbox"))
            .backdrop_color(Color32::from_black_alpha(170))
            .frame(Frame::NONE)
            .show(ctx, |ui| match (&ready, &notice) {
                (Some((uri, bytes, _)), _) => {
                    let max = screen.size() - vec2(80.0, 140.0);
                    let response = ui.add(
                        Image::from_bytes(uri.clone(), bytes.clone())
                            .max_size(max)
                            .fit_to_original_size(1.0 / ui.pixels_per_point())
                            .corner_radius(8)
                            .sense(Sense::click()),
                    );
                    response.clicked()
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
