//! The open session: a header, a find bar, and the records as blocks in a scroll area that
//! lays out only the blocks near the view. Block heights are estimated until a block is first
//! drawn; when a drawn height differs from the estimate, the view keeps the block at its top
//! where it was, so nothing jumps.

use std::collections::HashSet;
use std::ops::Range;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Label, Layout, Margin, Rect, RichText, ScrollArea,
    Sense, Stroke, Ui, UiBuilder, pos2, vec2,
};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use egui_phosphor::regular as icon;
use sessift::model::{Page, RecordView, SessionSummary};
use tokio::task::JoinHandle;

use crate::images::{Images, Owner, THUMB};
use crate::mac::{self, Palette};
use crate::marks::Marks;
use crate::service::{ImageKey, Service, SessionKey};
use crate::style;
use crate::thread::{self, Block, Call, Hit, Place, Spot};

/// Widest the text column gets; wider windows centre it.
const COLUMN: f32 = 980.0;
const GAP: f32 = 12.0;
/// Laid out beyond the view on each side, so short scrolls find blocks ready.
const OVERSCAN: f32 = 600.0;
/// Lines and characters of a tool call or output shown before "show all".
const TEXT_LINES: usize = 400;
const TEXT_CHARS: usize = 20_000;
/// Thumbnails shown under a folded run of tool calls.
const RUN_IMAGES: usize = 12;

pub struct Convo {
    pub load: u64,
    pub key: SessionKey,
    pub source: String,
    pub title: String,
    pub summary: Option<SessionSummary>,
    pub records: Vec<RecordView>,
    pub total: Option<u32>,
    pub loading: bool,
    pub error: Option<String>,
    blocks: Vec<Block>,
    heights: Vec<f32>,
    measured_width: f32,
    open_runs: HashSet<usize>,
    open_calls: HashSet<usize>,
    /// Records shown past [`TEXT_LINES`].
    whole: HashSet<usize>,
    /// Records being read again in full.
    fetching: HashSet<usize>,
    /// Jump to this record once it has loaded (a search hit).
    target: Option<String>,
    flash: Option<(usize, Instant)>,
    scroll_to: Option<ScrollTo>,
    /// Where the match being scrolled to is in its block (top, bottom), once it was drawn.
    spot: Option<(f32, f32)>,
    /// The blocks laid out in the last frame.
    drawn: Range<usize>,
    /// The first block in view and how far the view's top is into it, last frame.
    anchor: Option<(usize, f32)>,
    /// Keep the end in view (after "末尾") until the user scrolls or clicks.
    follow_end: bool,
    /// Scroll by this much on the next frame (keyboard).
    scroll_by: Option<f32>,
    view_top: f32,
    view_height: f32,
    resized: bool,
    pub hide_tools: bool,
    find: Find,
    /// The words of the search across sessions, marked while the find bar is closed.
    searched: Vec<String>,
    marks: Marks,
    task: Option<JoinHandle<()>>,
}

#[derive(Debug, Clone, Copy)]
pub enum KeyScroll {
    Page(f32),
    Start,
    End,
}

#[derive(Debug, Clone, Copy)]
enum ScrollTo {
    Block(usize),
    /// The match `marks.wanted`, in this block.
    Match(usize),
    Top,
}

#[derive(Default)]
struct Find {
    open: bool,
    focus: bool,
    query: String,
    /// What `hits` answers.
    searched: String,
    /// The records changed since: look again, staying on the same match.
    stale: bool,
    hits: Vec<Hit>,
    at: usize,
}

/// What a block needs besides the conversation.
pub struct Cx<'a> {
    pub service: &'a Service,
    pub images: &'a mut Images,
    pub md: &'a mut CommonMarkCache,
    pub toast: &'a mut Option<(String, Instant)>,
}

impl Drop for Convo {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Convo {
    pub fn new(
        load: u64,
        key: SessionKey,
        source: String,
        title: String,
        target: Option<String>,
        task: JoinHandle<()>,
    ) -> Self {
        Self {
            load,
            key,
            source,
            title,
            summary: None,
            records: Vec::new(),
            total: None,
            loading: true,
            error: None,
            blocks: Vec::new(),
            heights: Vec::new(),
            measured_width: 0.0,
            open_runs: HashSet::new(),
            open_calls: HashSet::new(),
            whole: HashSet::new(),
            fetching: HashSet::new(),
            target,
            flash: None,
            scroll_to: None,
            spot: None,
            drawn: 0..0,
            anchor: None,
            follow_end: false,
            scroll_by: None,
            view_top: 0.0,
            view_height: 0.0,
            resized: false,
            hide_tools: false,
            find: Find::default(),
            searched: Vec::new(),
            marks: Marks::default(),
            task: Some(task),
        }
    }

    pub fn page(&mut self, result: Result<Page, String>) {
        match result {
            Ok(page) => {
                self.total = page.total;
                if page.next_offset.is_none() || page.records.is_empty() {
                    self.loading = false;
                }
                // Pages arrive in order; ignore one that does not continue what we have.
                if page.offset as usize == self.records.len() {
                    self.records
                        .extend(page.records.into_iter().map(thread::for_display));
                    self.rebuild();
                }
            }
            Err(err) => {
                self.error = Some(err);
                self.loading = false;
            }
        }
        self.seek_target();
    }

    pub fn full(&mut self, index: usize, result: Result<RecordView, String>) {
        self.fetching.remove(&index);
        match result {
            Ok(record) => {
                if let Some(slot) = self.records.get_mut(index)
                    && slot.record_id == record.record_id
                {
                    *slot = thread::for_display(record);
                    self.find.stale = true;
                    self.forget_height_of_record(index);
                }
            }
            Err(err) => self.error = Some(err),
        }
    }

    fn rebuild(&mut self) {
        let blocks = thread::blocks(&self.records);
        let same = self
            .blocks
            .iter()
            .zip(&blocks)
            .take_while(|(a, b)| a == b)
            .count();
        self.heights.truncate(same);
        self.blocks = blocks;
        // Estimated when next laid out.
        self.heights.resize(self.blocks.len(), f32::NAN);
        self.find.stale = true;
    }

    fn forget_height_of_record(&mut self, record: usize) {
        if let Some(b) = self
            .blocks
            .iter()
            .position(|b| b.records().contains(&record))
        {
            self.heights[b] = f32::NAN;
        }
    }

    fn forget_heights(&mut self) {
        self.heights.iter_mut().for_each(|h| *h = f32::NAN);
    }

    fn seek_target(&mut self) {
        let Some(target) = &self.target else { return };
        let Some(record) = self.records.iter().position(|r| &r.record_id == target) else {
            return;
        };
        self.target = None;
        let Some(block) = self
            .blocks
            .iter()
            .position(|b| b.records().contains(&record))
        else {
            return;
        };
        // The first of the words in it.
        let text = thread::fold(&self.records[record].text);
        let at = self
            .searched
            .iter()
            .filter_map(|term| text.find(term.as_str()))
            .min();
        self.reveal(&Hit {
            block,
            spot: Spot {
                place: Place::Record(record),
                nth: 0,
            },
            at: at.unwrap_or(0),
        });
        self.flash = Some((block, Instant::now()));
    }

    /// Scroll to a match, opening the run and call that hold it.
    fn reveal(&mut self, hit: &Hit) {
        let b = hit.block;
        if let Block::Tools(calls) = &self.blocks[b] {
            let mut opened = calls.len() > 1 && self.open_runs.insert(self.blocks[b].key());
            if let Place::Record(r) = hit.spot.place {
                if let Some(call) = calls.iter().find(|c| c.records().any(|x| x == r)) {
                    opened |= self.open_calls.insert(call.key());
                }
                let head = thread::head(&self.records[r].text, TEXT_LINES, TEXT_CHARS);
                if hit.at >= thread::fold(head).len() {
                    opened |= self.whole.insert(r);
                }
            }
            if opened {
                self.heights[b] = f32::NAN;
            }
            self.hide_tools = false;
        }
        self.scroll_to = Some(ScrollTo::Match(b));
        self.marks.wanted = Some(hit.spot);
        self.spot = None;
        self.follow_end = false;
        self.flash = None;
    }

    /// Mark the words of the search across sessions (none when it is empty).
    pub fn highlight(&mut self, query: &str) {
        self.searched = sessift::text::query_terms(query)
            .iter()
            .map(|t| thread::fold(t))
            .collect();
    }

    pub fn view_top(&self) -> f32 {
        self.view_top
    }

    pub fn scroll_to_end(&mut self) {
        self.scroll_to = None;
        self.follow_end = true;
    }

    /// Keyboard scrolling: pages (+1 down, -1 up), or the start and the end.
    pub fn key_scroll(&mut self, key: KeyScroll) {
        match key {
            KeyScroll::Page(dir) => {
                self.follow_end = false;
                self.scroll_by = Some(dir * (self.view_height - 60.0).max(100.0));
            }
            KeyScroll::Start => {
                self.follow_end = false;
                self.scroll_to = Some(ScrollTo::Top);
            }
            KeyScroll::End => self.scroll_to_end(),
        }
    }

    pub fn expand_all(&mut self) {
        self.set_all_tools(true);
    }

    fn set_all_tools(&mut self, open: bool) {
        self.open_runs.clear();
        self.open_calls.clear();
        if open {
            for block in &self.blocks {
                if let Block::Tools(calls) = block {
                    self.open_runs.insert(block.key());
                    self.open_calls.extend(calls.iter().map(Call::key));
                }
            }
        }
        self.forget_heights();
    }

    pub fn open_find(&mut self) {
        self.find.open = true;
        self.find.focus = true;
    }

    /// Find `query` and go to its match `nth` (from 0), as typing and stepping would.
    pub fn find_text(&mut self, query: &str, nth: usize) {
        self.find.open = true;
        self.find.query = query.to_string();
        self.search();
        self.step_hit(nth as isize);
    }

    /// Close the find bar if it is open, and with it all highlighting. Says whether it was.
    pub fn close_find(&mut self) -> bool {
        if self.find.open && !self.find.query.trim().is_empty() {
            self.searched.clear();
        }
        std::mem::replace(&mut self.find.open, false)
    }

    // ----- images -----

    /// The images on show, in the order they appear: (record, index in it, block). Tool calls
    /// show only their outputs' images, and none while tool calls are hidden.
    fn image_slots(&self) -> Vec<(usize, u32, usize)> {
        let mut slots = Vec::new();
        for (b, block) in self.blocks.iter().enumerate() {
            if self.hidden(b) {
                continue;
            }
            let records: Vec<usize> = match block {
                Block::Message(r) => vec![*r],
                Block::Tools(calls) => calls.iter().filter_map(|c| c.result).collect(),
            };
            for r in records {
                slots.extend((0..self.records[r].images.len() as u32).map(|i| (r, i, b)));
            }
        }
        slots
    }

    fn image_at(&self, slots: &[(usize, u32, usize)], key: &ImageKey) -> Option<usize> {
        if key.machine != self.key.machine || key.session_id != self.key.session_id {
            return None;
        }
        slots
            .iter()
            .position(|&(r, i, _)| i == key.index && self.records[r].record_id == key.record_id)
    }

    /// Which of the session's images `key` is (from 1), and how many there are.
    pub fn image_position(&self, key: &ImageKey) -> Option<(usize, usize)> {
        let slots = self.image_slots();
        self.image_at(&slots, key).map(|at| (at + 1, slots.len()))
    }

    /// The image `by` steps from `key` (negative: earlier), none past either end. Scrolls to
    /// it when it is in another block, so closing the enlarged view lands there.
    pub fn step_image(&mut self, key: &ImageKey, by: isize) -> Option<ImageKey> {
        let slots = self.image_slots();
        let at = self.image_at(&slots, key)?;
        let &(r, index, b) = slots.get(at.checked_add_signed(by)?)?;
        if b != slots[at].2 {
            self.scroll_to = Some(ScrollTo::Block(b));
            self.follow_end = false;
        }
        Some(ImageKey {
            machine: self.key.machine.clone(),
            session_id: self.key.session_id.clone(),
            record_id: self.records[r].record_id.clone(),
            index,
        })
    }

    // ----- drawing -----

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let p = Palette::of(ui);
        self.toolbar(ui, cx);
        if self.find.open {
            self.find_bar(ui);
            self.marks.set_terms([self.find.query.as_str()]);
            self.marks.current = self.find.hits.get(self.find.at).map(|h| h.spot);
        } else {
            self.marks
                .set_terms(self.searched.iter().map(String::as_str));
            self.marks.current = None;
        }
        if let Some(err) = &self.error {
            Frame::new()
                .inner_margin(Margin::symmetric(20, 6))
                .show(ui, |ui| {
                    ui.add(Label::new(RichText::new(err).color(p.red)).wrap());
                });
        }
        if self.records.is_empty() {
            ui.add_space(60.0);
            ui.vertical_centered(|ui| {
                if self.loading {
                    ui.add(egui::Spinner::new().size(18.0).color(p.secondary));
                } else if self.error.is_none() {
                    ui.label(RichText::new("这个会话没有记录").color(p.secondary));
                }
            });
            return;
        }
        self.body(ui, cx);
    }

    /// The bar across the top: title and where the session is from on the left, view
    /// controls on the right. Its empty parts drag the window.
    fn toolbar(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let p = Palette::of(ui);
        let full = ui.max_rect();
        let bar = Rect::from_min_size(full.min, vec2(full.width(), mac::TOOLBAR));
        mac::drag_area(ui, bar, "convo");

        // Right: the controls, laid out first so the title knows how much room is left.
        let controls = ui
            .scope_builder(
                UiBuilder::new()
                    .max_rect(bar.shrink2(vec2(12.0, 0.0)))
                    .layout(Layout::right_to_left(Align::Center)),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if mac::icon_button(ui, icon::MAGNIFYING_GLASS, "查找（⌘F）", self.find.open)
                        .clicked()
                        && !self.close_find()
                    {
                        self.open_find();
                    }
                    let copy = mac::icon_button(ui, icon::COPY, "复制", false);
                    egui::Popup::menu(&copy).show(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let resume = self.resume_command(cx.service);
                        if mac::menu_item(ui, "复制恢复命令", false, 160.0)
                            .on_hover_text(&resume)
                            .clicked()
                        {
                            ui.ctx().copy_text(resume);
                            *cx.toast = Some(("已复制恢复命令".into(), Instant::now()));
                        }
                        if mac::menu_item(ui, "复制会话 ID", false, 160.0).clicked() {
                            ui.ctx().copy_text(self.key.session_id.clone());
                            *cx.toast = Some(("已复制会话 ID".into(), Instant::now()));
                        }
                    });
                    ui.add_space(8.0);
                    if mac::icon_button(ui, icon::ARROW_LINE_DOWN, "末尾（End）", false).clicked()
                    {
                        self.key_scroll(KeyScroll::End);
                    }
                    if mac::icon_button(ui, icon::ARROW_LINE_UP, "开头（Home）", false).clicked()
                    {
                        self.key_scroll(KeyScroll::Start);
                    }
                    ui.add_space(8.0);
                    if mac::icon_button(
                        ui,
                        icon::ARROWS_IN_LINE_VERTICAL,
                        "折叠全部工具调用",
                        false,
                    )
                    .clicked()
                    {
                        self.set_all_tools(false);
                    }
                    if mac::icon_button(
                        ui,
                        icon::ARROWS_OUT_LINE_VERTICAL,
                        "展开全部工具调用",
                        false,
                    )
                    .clicked()
                    {
                        self.set_all_tools(true);
                    }
                    ui.add_space(8.0);
                    let mut shown = usize::from(self.hide_tools);
                    if mac::segmented(ui, &mut shown, &["全部", "只看对话"]) {
                        self.hide_tools = shown == 1;
                        self.forget_heights();
                    }
                },
            )
            .response
            .rect;

        // Left: title, and a line saying where the session is from.
        let title = self
            .summary
            .as_ref()
            .and_then(|s| s.title.clone())
            .unwrap_or_else(|| self.title.clone());
        let left = Rect::from_min_max(
            pos2(bar.left() + 20.0, bar.top() + 8.0),
            pos2(
                (controls.left() - 16.0).max(bar.left() + 60.0),
                bar.bottom(),
            ),
        );
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(left)
                .layout(Layout::top_down(Align::Min)),
            |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(
                    Label::new(
                        mac::semibold(
                            if title.is_empty() {
                                "（无标题）"
                            } else {
                                &title
                            },
                            14.0,
                        )
                        .color(p.text),
                    )
                    .truncate()
                    .selectable(false),
                );
                let mut parts = vec![style::source_name(&self.source).to_string()];
                parts.push(if self.key.machine == sessift::config::LOCAL {
                    "本机".into()
                } else {
                    self.key.machine.clone()
                });
                if let Some(s) = &self.summary {
                    if let Some(dir) = s.cwd.as_deref() {
                        parts.push(tilde(dir));
                    }
                    parts.push(style::span(s.started_ms, s.last_ms));
                    if let Some(n) = s.message_count {
                        parts.push(format!("{n} 条消息"));
                    }
                    if let Some(kind) = s.kind.as_deref().filter(|k| *k != "main") {
                        parts.push(style::kind_name(kind).into());
                    }
                }
                if self.loading
                    && let Some(total) = self.total
                {
                    parts.push(format!("读取中 {}/{total}", self.records.len()));
                }
                ui.add(
                    Label::new(
                        RichText::new(parts.join(" · "))
                            .size(11.0)
                            .color(p.secondary),
                    )
                    .truncate()
                    .selectable(false),
                );
            },
        );
        ui.allocate_rect(bar, Sense::hover());
        ui.painter().hline(
            full.x_range(),
            bar.bottom() - 0.5,
            Stroke::new(1.0, p.separator),
        );
    }

    fn resume_command(&self, service: &Service) -> String {
        let target = sessift::pick::Target {
            machine: self.key.machine.clone(),
            session_id: self.key.session_id.clone(),
            source_path: self.key.source_path.clone(),
        };
        let transport = (self.key.machine != sessift::config::LOCAL)
            .then(|| service.config().spec(&self.key.machine).ok())
            .flatten()
            .map(|spec| spec.transport);
        sessift::pick::build_resume(
            &target,
            self.summary.as_ref(),
            transport.as_ref(),
            sessift::pick::ShellKind::from_env(),
        )
    }

    /// Safari's find bar: a strip under the toolbar.
    fn find_bar(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let response = Frame::new()
            .fill(p.fill)
            .inner_margin(Margin::symmetric(16, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let edit = ui
                        .scope(|ui| {
                            ui.set_width(300.0);
                            mac::search_field(ui, &mut self.find.query, "在这个会话里查找", "find")
                        })
                        .inner;
                    if std::mem::take(&mut self.find.focus) {
                        edit.request_focus();
                    }
                    self.search();
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let back = ui.input(|i| i.modifiers.shift);
                    if mac::icon_button(ui, icon::CARET_UP, "上一个（⇧↩）", false).clicked()
                        || (enter && back)
                    {
                        self.step_hit(-1);
                    }
                    if mac::icon_button(ui, icon::CARET_DOWN, "下一个（↩）", false).clicked()
                        || (enter && !back)
                    {
                        self.step_hit(1);
                    }
                    if enter {
                        edit.request_focus();
                    }
                    let n = self.find.hits.len();
                    if !self.find.query.trim().is_empty() {
                        let label = if n == 0 {
                            "没有找到".to_string()
                        } else {
                            format!("第 {} 处，共 {n} 处", self.find.at + 1)
                        };
                        ui.label(RichText::new(label).size(12.0).color(p.secondary));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("完成").clicked() {
                            self.close_find();
                        }
                    });
                });
            })
            .response;
        ui.painter().hline(
            response.rect.x_range(),
            response.rect.bottom() - 0.5,
            Stroke::new(1.0, p.separator),
        );
    }

    /// Bring the matches up to date with the query and the records. A new query goes to its
    /// first match; more records leave the view alone.
    fn search(&mut self) {
        let query = self.find.query.trim();
        let new = query != self.find.searched;
        if !new && !self.find.stale {
            return;
        }
        self.find.searched = query.to_string();
        self.find.stale = false;
        let hits = thread::find(&self.records, &self.blocks, query);
        let old = std::mem::replace(&mut self.find.hits, hits);
        let here = old.get(self.find.at).filter(|_| !new);
        self.find.at = here
            .and_then(|old| self.find.hits.iter().position(|h| h.spot == old.spot))
            .unwrap_or(0);
        if here.is_none() {
            self.goto_hit();
        }
    }

    fn step_hit(&mut self, by: isize) {
        let n = self.find.hits.len() as isize;
        if n == 0 {
            return;
        }
        self.find.at = (self.find.at as isize + by).rem_euclid(n) as usize;
        self.goto_hit();
    }

    fn goto_hit(&mut self) {
        if let Some(hit) = self.find.hits.get(self.find.at).copied() {
            self.reveal(&hit);
        }
    }

    fn hidden(&self, b: usize) -> bool {
        self.hide_tools && matches!(self.blocks[b], Block::Tools(_))
    }

    fn body(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let full_width = ui.available_width();
        let width = (full_width - 24.0).min(COLUMN);
        if (width - self.measured_width).abs() > 1.0 {
            // Wrapping changes with the width: measure everything again.
            self.measured_width = width;
            self.forget_heights();
            self.resized = true;
        }
        for b in 0..self.blocks.len() {
            if self.heights[b].is_nan() {
                self.heights[b] = self.estimate(b, width);
            }
        }
        let mut offsets = Vec::with_capacity(self.blocks.len() + 1);
        let mut y = 0.0;
        for b in 0..self.blocks.len() {
            offsets.push(y);
            if !self.hidden(b) {
                y += self.heights[b];
            }
        }
        let total = y;
        offsets.push(total);

        let mut area = ScrollArea::vertical()
            .id_salt(("convo", self.load))
            .auto_shrink(false)
            .animated(false);
        let view_height = ui.available_height();
        self.view_height = view_height;
        if self.follow_end
            && ui.input(|i| i.smooth_scroll_delta().y != 0.0 || i.pointer.any_pressed())
        {
            self.follow_end = false;
        }
        let end = (total + 40.0 - view_height).max(0.0);
        // A jump is applied again each frame until the heights it lands among are measured.
        let wanted = if self.follow_end {
            Some(end)
        } else if let Some(by) = self.scroll_by.take() {
            Some((self.view_top + by).clamp(0.0, end))
        } else {
            let jump = match self.scroll_to {
                Some(ScrollTo::Top) => Some(0.0),
                Some(ScrollTo::Block(b)) => Some((offsets[b] - 8.0).max(0.0)),
                Some(ScrollTo::Match(b)) => self.match_offset(b, offsets[b], end),
                None => None,
            };
            jump.or_else(|| {
                self.anchor
                    .take()
                    .filter(|_| std::mem::take(&mut self.resized))
                    .map(|(b, into)| offsets[b.min(self.blocks.len() - 1)] + into)
            })
        };
        // The wanted match is looked for as long as the view is on its way there.
        let aimed = self.spot.is_some();
        if !matches!(self.scroll_to, Some(ScrollTo::Match(_))) {
            self.marks.wanted = None;
        }
        if let Some(y) = wanted {
            area = area.vertical_scroll_offset(y);
            self.anchor = None;
        }

        let mut changed = false;
        let output = area.show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().min;
            let left = origin.x + ((ui.available_width() - width) / 2.0).max(0.0);
            ui.set_min_size(vec2(ui.available_width(), total + 40.0));
            self.view_top = viewport.min.y;
            let from = viewport.min.y - OVERSCAN;
            let to = viewport.max.y + OVERSCAN;
            let first = offsets[..self.blocks.len()]
                .partition_point(|&o| o < from)
                .saturating_sub(1);
            let mut anchor = None;
            self.drawn = first..first;
            for (b, &offset) in offsets
                .iter()
                .enumerate()
                .take(self.blocks.len())
                .skip(first)
            {
                if offset > to {
                    break;
                }
                if self.hidden(b) {
                    continue;
                }
                let top = origin.y + offsets[b];
                let rect = Rect::from_min_size(pos2(left, top), vec2(width, 100_000.0));
                let key = self.blocks[b].key();
                let background = ui.painter().add(egui::Shape::Noop);
                let response = ui
                    .scope_builder(
                        UiBuilder::new()
                            .max_rect(rect)
                            .id_salt(("block", key))
                            .layout(Layout::top_down(Align::Min)),
                        |ui| {
                            ui.set_width(width);
                            self.block(ui, cx, b);
                        },
                    )
                    .response;
                self.drawn.end = b + 1;
                if let Some(found) = self.marks.found.take() {
                    self.spot = Some((found.top() - top, found.bottom() - top));
                }
                let height = response.rect.height() + GAP;
                if let Some((flashed, at)) = self.flash
                    && flashed == b
                {
                    let fade = 1.0 - at.elapsed().as_secs_f32() / 1.6;
                    if fade > 0.0 {
                        let color = ui.visuals().selection.bg_fill.gamma_multiply(0.5 * fade);
                        ui.painter().set(
                            background,
                            egui::Shape::rect_filled(
                                response.rect.expand(4.0),
                                CornerRadius::same(8),
                                color,
                            ),
                        );
                        ui.ctx().request_repaint_after(Duration::from_millis(30));
                    } else {
                        self.flash = None;
                    }
                }
                if anchor.is_none() && offsets[b] + self.heights[b] > viewport.min.y {
                    anchor = Some((b, viewport.min.y - offsets[b]));
                }
                if (height - self.heights[b]).abs() > 0.5 {
                    self.heights[b] = height;
                    changed = true;
                }
            }
            anchor
        });
        if let Some(anchor) = output.inner {
            self.anchor = Some(anchor);
        }
        if changed {
            // Lay out again with the measured heights, keeping the block in view in place.
            self.resized = true;
            ui.ctx().request_repaint();
        } else if let Some(ScrollTo::Match(b)) = self.scroll_to
            && !aimed
        {
            // Now that the match has been drawn, go to it. One that is not in the text as
            // drawn (a link's address) leaves its block to go to.
            if self.spot.is_none() && (self.drawn.contains(&b) || self.hidden(b)) {
                self.scroll_to = Some(ScrollTo::Block(b));
                self.flash = Some((b, Instant::now()));
            }
            ui.ctx().request_repaint();
        } else {
            self.scroll_to = None;
        }
    }

    /// Where to scroll for the wanted match, in block `b` at `offset`: a third down the view,
    /// or nowhere when it is in view already. Its block first, when that is not laid out yet.
    fn match_offset(&self, b: usize, offset: f32, end: f32) -> Option<f32> {
        let Some((top, bottom)) = self.spot else {
            return (!self.drawn.contains(&b)).then_some((offset - 8.0).clamp(0.0, end));
        };
        let (top, bottom) = (offset + top, offset + bottom);
        let margin = (self.view_height / 8.0).min(40.0);
        let view = self.view_top + margin..=self.view_top + self.view_height - margin;
        let at = (top - self.view_height / 3.0).clamp(0.0, end);
        // Near the start or the end there may be nothing left to scroll.
        let in_view = view.contains(&top) && view.contains(&bottom);
        (!in_view).then_some(at)
    }

    /// A height to lay out with until the block is drawn.
    fn estimate(&self, b: usize, width: f32) -> f32 {
        let text_height = |text: &str, char_width: f32, line: f32, cap: usize| {
            let per_line = ((width - 40.0) / char_width).max(10.0);
            let lines: f32 = text
                .lines()
                .take(cap)
                .map(|l| (style::display_width(l) as f32 / per_line).ceil().max(1.0))
                .sum();
            lines * line
        };
        let images = |r: usize| {
            if self.records[r].images.is_empty() {
                0.0
            } else {
                THUMB.y + 12.0
            }
        };
        match &self.blocks[b] {
            Block::Message(r) => {
                let record = &self.records[*r];
                44.0 + text_height(&record.text, 7.6, 21.0, usize::MAX) + images(*r) + GAP
            }
            Block::Tools(calls) => {
                let run_open = calls.len() == 1 || self.open_runs.contains(&self.blocks[b].key());
                let header = if calls.len() == 1 { 0.0 } else { 34.0 };
                if !run_open {
                    let any_images = calls
                        .iter()
                        .flat_map(Call::records)
                        .any(|r| !self.records[r].images.is_empty());
                    return header + if any_images { THUMB.y + 12.0 } else { 0.0 } + GAP;
                }
                let mut h = header;
                for call in calls {
                    h += 32.0;
                    let images: f32 = call.records().map(images).sum();
                    h += images;
                    if self.open_calls.contains(&call.key()) {
                        for r in call.records() {
                            h += 28.0 + text_height(&self.records[r].text, 7.4, 18.0, TEXT_LINES);
                        }
                    }
                }
                h + GAP
            }
        }
    }

    fn block(&mut self, ui: &mut Ui, cx: &mut Cx, b: usize) {
        match self.blocks[b].clone() {
            Block::Message(r) => self.message(ui, cx, r),
            Block::Tools(calls) => self.tools(ui, cx, b, &calls),
        }
    }

    fn message(&mut self, ui: &mut Ui, cx: &mut Cx, r: usize) {
        let record = &self.records[r];
        let p = Palette::of(ui);
        let (who, fill, accent) = match record.role.as_str() {
            "user" => ("你".to_string(), p.user, p.accent),
            "summary" => (format!("{} 回顾", icon::SPARKLE), p.fill, p.secondary),
            _ => (
                style::source_name(&self.source).to_string(),
                Color32::TRANSPARENT,
                style::source_color(&self.source),
            ),
        };
        let owner = Owner {
            machine: &self.key.machine,
            session_id: &self.key.session_id,
        };
        Frame::new()
            .fill(fill)
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(16, 11))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.style_mut()
                    .text_styles
                    .insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
                ui.style_mut()
                    .text_styles
                    .insert(egui::TextStyle::Monospace, egui::FontId::monospace(12.5));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(mac::semibold(who, 12.0).color(accent));
                    ui.label(
                        RichText::new(style::clock(record.ts_ms))
                            .size(11.0)
                            .color(p.secondary),
                    );
                    if record.truncated {
                        ui.label(
                            RichText::new(format!(
                                "太长，只显示了前 {} 字",
                                record.text.chars().count()
                            ))
                            .size(11.0)
                            .color(p.secondary),
                        );
                    }
                });
                ui.add_space(3.0);
                self.marks.show(ui, Some(Place::Record(r)), |ui| {
                    if record.role == "user" {
                        let text = RichText::new(record.text.trim_end()).color(p.text);
                        ui.add(Label::new(text).wrap());
                    } else {
                        CommonMarkViewer::new().show(ui, cx.md, &record.text);
                    }
                });
                if !record.images.is_empty() {
                    ui.add_space(6.0);
                    cx.images.thumbnails(ui, cx.service, &owner, record);
                }
            });
    }

    fn tools(&mut self, ui: &mut Ui, cx: &mut Cx, b: usize, calls: &[Call]) {
        if calls.len() == 1 {
            self.call(ui, cx, b, &calls[0]);
            return;
        }
        let key = self.blocks[b].key();
        let open = self.open_runs.contains(&key);
        let summary = thread::run_summary(&self.records, calls);
        let errors = calls
            .iter()
            .filter_map(|c| c.result)
            .filter(|&r| thread::is_error(&self.records[r].text))
            .count();
        let p = Palette::of(ui);
        let clicked = row(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(
                RichText::new(if open {
                    icon::CARET_DOWN
                } else {
                    icon::CARET_RIGHT
                })
                .size(12.0)
                .color(p.secondary),
            );
            ui.label(RichText::new(icon::STACK).size(14.0).color(p.secondary));
            ui.label(mac::semibold(format!("{} 次工具调用", calls.len()), 12.5).color(p.text));
            self.marks.show(ui, None, |ui| {
                ui.add(
                    Label::new(RichText::new(summary).size(12.0).color(p.secondary))
                        .truncate()
                        .selectable(false),
                )
            });
            if errors > 0 {
                ui.label(
                    RichText::new(format!("{} {errors} 个出错", icon::WARNING_CIRCLE))
                        .size(12.0)
                        .color(p.red),
                );
            }
        });
        if clicked {
            if open {
                self.open_runs.remove(&key);
            } else {
                self.open_runs.insert(key);
            }
            self.heights[b] = f32::NAN;
        }
        if open {
            ui.indent(("run", key), |ui| {
                for call in calls {
                    self.call(ui, cx, b, call);
                }
            });
        } else {
            // Images stay in sight even with the run folded.
            let owner = Owner {
                machine: &self.key.machine,
                session_id: &self.key.session_id,
            };
            let with_images: Vec<&RecordView> = calls
                .iter()
                .filter_map(|c| c.result)
                .map(|r| &self.records[r])
                .filter(|r| !r.images.is_empty())
                .collect();
            if !with_images.is_empty() {
                ui.add_space(4.0);
                let more = cx
                    .images
                    .gallery(ui, cx.service, &owner, &with_images, RUN_IMAGES);
                if more {
                    self.open_runs.insert(key);
                    self.heights[b] = f32::NAN;
                }
            }
        }
    }

    fn call(&mut self, ui: &mut Ui, cx: &mut Cx, b: usize, call: &Call) {
        let key = call.key();
        let open = self.open_calls.contains(&key);
        let name = thread::tool_name(&self.records, call);
        let input = call
            .call
            .map(|r| self.records[r].text.as_str())
            .unwrap_or_default();
        let output = call.result.map(|r| &self.records[r]);
        let failed = output.is_some_and(|o| thread::is_error(&o.text));
        let right = match output {
            Some(o) => {
                let size = if o.truncated {
                    format!("{} 字", o.total_chars)
                } else {
                    format!("{} 行", thread::line_count(&o.text))
                };
                if o.images.is_empty() {
                    size
                } else {
                    format!("{size} · {} 张图", o.images.len())
                }
            }
            None => "无输出".into(),
        };
        let p = Palette::of(ui);
        let clicked = row(ui, |ui| {
            egui::containers::Sides::new()
                .shrink_left()
                .truncate()
                .show(
                    ui,
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(
                            RichText::new(if open {
                                icon::CARET_DOWN
                            } else {
                                icon::CARET_RIGHT
                            })
                            .size(12.0)
                            .color(p.secondary),
                        );
                        ui.label(RichText::new(tool_icon(&name)).size(14.0).color(if failed {
                            p.red
                        } else {
                            p.secondary
                        }));
                        self.marks.show(ui, Some(Place::Call(key)), |ui| {
                            ui.label(mac::semibold(&name, 12.5).color(p.text));
                        });
                        self.marks.show(ui, None, |ui| {
                            ui.add(
                                Label::new(
                                    RichText::new(thread::call_line(input, 200))
                                        .monospace()
                                        .size(11.5)
                                        .color(p.secondary),
                                )
                                .truncate()
                                .selectable(false),
                            );
                        });
                    },
                    |ui| {
                        if failed {
                            ui.label(
                                RichText::new(format!("{} 出错", icon::WARNING_CIRCLE))
                                    .size(11.5)
                                    .color(p.red),
                            );
                        }
                        ui.label(RichText::new(&right).size(11.0).color(p.secondary));
                    },
                );
        });
        if clicked {
            if open {
                self.open_calls.remove(&key);
            } else {
                self.open_calls.insert(key);
                // Fetch outputs that came cut short.
                for r in call.records() {
                    if self.records[r].truncated && self.fetching.insert(r) {
                        cx.service.full(self.load, &self.key, r);
                    }
                }
            }
            self.heights[b] = f32::NAN;
        }
        let owner_machine = self.key.machine.clone();
        let owner_session = self.key.session_id.clone();
        let owner = Owner {
            machine: &owner_machine,
            session_id: &owner_session,
        };
        if open {
            ui.indent(("call", key), |ui| {
                if let Some(r) = call.call {
                    self.code(ui, b, r, false);
                }
                if let Some(r) = call.result {
                    self.code(ui, b, r, failed);
                }
            });
        }
        if let Some(r) = call.result
            && !self.records[r].images.is_empty()
        {
            ui.indent(("images", key), |ui| {
                cx.images
                    .thumbnails(ui, cx.service, &owner, &self.records[r]);
            });
        }
    }

    /// A tool call or output in a code box, cut at [`TEXT_LINES`] lines until asked.
    fn code(&mut self, ui: &mut Ui, b: usize, r: usize, failed: bool) {
        let record = &self.records[r];
        let p = Palette::of(ui);
        let fill = if failed { p.red_fill } else { p.code };
        let lines = thread::line_count(&record.text);
        let shown: &str = if self.whole.contains(&r) {
            &record.text
        } else {
            thread::head(&record.text, TEXT_LINES, TEXT_CHARS)
        };
        let fetching = self.fetching.contains(&r);
        let mut show_all = false;
        Frame::new()
            .fill(fill)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let label = if record.role == "tool_use" {
                    "调用"
                } else {
                    "输出"
                };
                ui.label(mac::semibold(label, 11.0).color(p.secondary));
                if shown.is_empty() {
                    ui.label(RichText::new("（空）").color(p.secondary));
                } else {
                    self.marks.show(ui, Some(Place::Record(r)), |ui| {
                        let text = RichText::new(shown).monospace().size(12.0).color(p.text);
                        ui.add(Label::new(text).wrap());
                    });
                }
                if shown.len() < record.text.len()
                    && ui
                        .link(format!(
                            "显示全部（{lines} 行，{} 字）",
                            record.text.chars().count()
                        ))
                        .clicked()
                {
                    show_all = true;
                }
                if record.truncated {
                    if fetching {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("读取完整内容…").weak());
                        });
                    } else {
                        ui.label(
                            RichText::new(format!(
                                "（太长，只显示了前 {} 字，共 {} 字）",
                                record.text.chars().count(),
                                record.total_chars
                            ))
                            .small()
                            .weak(),
                        );
                    }
                }
            });
        if show_all {
            self.whole.insert(r);
            self.heights[b] = f32::NAN;
        }
    }
}

/// A full-width clickable row on a quiet fill; says whether it was clicked.
fn row(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) -> bool {
    let p = Palette::of(ui);
    let background = ui.painter().add(egui::Shape::Noop);
    let overlay = ui.painter().add(egui::Shape::Noop);
    let response = Frame::new()
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(contents);
        })
        .response
        .interact(Sense::click());
    let radius = CornerRadius::same(8);
    ui.painter().set(
        background,
        egui::Shape::rect_filled(response.rect, radius, p.fill),
    );
    let over = if response.is_pointer_button_down_on() {
        p.fill_press
    } else if response.hovered() {
        p.fill_hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().set(
        overlay,
        egui::Shape::rect_filled(response.rect, radius, over),
    );
    response.clicked()
}

/// An icon for a tool, after its name.
fn tool_icon(name: &str) -> &'static str {
    let name = name.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    if has(&["screenshot", "snapshot"]) {
        icon::CAMERA
    } else if has(&[
        "bash",
        "shell",
        "exec",
        "terminal",
        "run_command",
        "command",
    ]) {
        icon::TERMINAL_WINDOW
    } else if has(&["edit", "write", "patch", "replace"]) {
        icon::PENCIL_SIMPLE
    } else if has(&["grep", "glob", "search", "find", "ls"]) {
        icon::MAGNIFYING_GLASS
    } else if has(&["read", "view", "cat"]) {
        icon::FILE_TEXT
    } else if has(&["fetch", "web", "browser", "navigate", "url"]) {
        icon::GLOBE
    } else if has(&["task", "agent"]) {
        icon::ROBOT
    } else if has(&["todo", "plan"]) {
        icon::LIST_CHECKS
    } else if name.starts_with("mcp__") {
        icon::PLUG
    } else {
        icon::WRENCH
    }
}

/// `/Users/alice/x` → `~/x`.
fn tilde(dir: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && dir.starts_with(&home) => {
            format!("~{}", &dir[home.len()..])
        }
        _ => dir.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sessift::model::ImageInfo;

    fn rec(id: &str, role: &str, images: usize) -> RecordView {
        RecordView {
            record_id: id.into(),
            ts_ms: 0,
            role: role.into(),
            tool_name: (role.starts_with("tool")).then(|| "Read".to_string()),
            text: "x".into(),
            total_chars: 1,
            truncated: false,
            images: (0..images)
                .map(|_| ImageInfo {
                    media_type: "image/png".into(),
                    bytes: 10,
                })
                .collect(),
        }
    }

    fn image(id: &str, index: u32) -> ImageKey {
        ImageKey {
            machine: "local".into(),
            session_id: "s".into(),
            record_id: id.into(),
            index,
        }
    }

    #[test]
    fn arrows_step_through_the_images_on_show() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let key = SessionKey {
            machine: "local".into(),
            session_id: "s".into(),
            source_path: String::new(),
        };
        let mut convo = Convo::new(1, key, "claude".into(), String::new(), None, {
            runtime.spawn(async {})
        });
        convo.page(Ok(Page {
            session_id: "s".into(),
            source_path: String::new(),
            offset: 0,
            total: None,
            next_offset: None,
            records: vec![
                rec("u", "user", 1),
                rec("call", "tool_use", 1),
                rec("out", "tool_result", 2),
                rec("a", "assistant", 1),
            ],
        }));
        // The tool call's own image is never shown, so it is skipped.
        assert_eq!(convo.image_position(&image("u", 0)), Some((1, 4)));
        assert_eq!(convo.image_position(&image("call", 0)), None);
        assert_eq!(convo.step_image(&image("u", 0), 1), Some(image("out", 0)));
        assert_eq!(convo.step_image(&image("out", 0), 1), Some(image("out", 1)));
        assert_eq!(convo.step_image(&image("out", 1), 1), Some(image("a", 0)));
        assert_eq!(convo.step_image(&image("a", 0), 1), None);
        assert_eq!(convo.step_image(&image("u", 0), -1), None);
        assert_eq!(convo.step_image(&image("a", 0), -1), Some(image("out", 1)));
        // Another session's image is not stepped from.
        let mut other = image("u", 0);
        other.session_id = "t".into();
        assert_eq!(convo.step_image(&other, 1), None);
        // With tool calls hidden, their images are skipped too.
        convo.hide_tools = true;
        assert_eq!(convo.image_position(&image("a", 0)), Some((2, 2)));
        assert_eq!(convo.step_image(&image("u", 0), 1), Some(image("a", 0)));
    }

    /// A conversation on show in a window that is not there.
    struct Window {
        ctx: egui::Context,
        service: Service,
        images: Images,
        md: CommonMarkCache,
        convo: Convo,
    }

    impl Window {
        const SIZE: egui::Vec2 = vec2(900.0, 600.0);

        fn new(records: Vec<RecordView>, target: Option<&str>, searched: &str) -> Self {
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::fonts::definitions());
            mac::apply(&ctx);
            let service = Service::offline(ctx.clone());
            let key = SessionKey {
                machine: "local".into(),
                session_id: "s".into(),
                source_path: String::new(),
            };
            let mut convo = Convo::new(
                1,
                key,
                "claude".into(),
                "t".into(),
                target.map(str::to_string),
                service.idle_task(),
            );
            convo.highlight(searched);
            convo.page(Ok(Page {
                session_id: "s".into(),
                source_path: String::new(),
                offset: 0,
                total: None,
                next_offset: None,
                records,
            }));
            Self {
                ctx,
                service,
                images: Images::default(),
                md: CommonMarkCache::default(),
                convo,
            }
        }

        /// Draw until the view has settled; the marked words in view then, top to bottom, and
        /// whether each is the current match.
        fn settle(&mut self) -> Vec<(String, bool)> {
            let mut marked = Vec::new();
            for _ in 0..12 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), Self::SIZE)),
                    ..Default::default()
                };
                let mut toast = None;
                let output = self.ctx.clone().run_ui(input, |ui| {
                    self.convo.show(
                        ui,
                        &mut Cx {
                            service: &self.service,
                            images: &mut self.images,
                            md: &mut self.md,
                            toast: &mut toast,
                        },
                    );
                });
                marked = crate::marks::tests::marked(&output.shapes);
            }
            assert!(self.convo.scroll_to.is_none(), "the view settles");
            marked.into_iter().map(|m| (m.text, m.current)).collect()
        }
    }

    /// 200 lines, with `words` on some of them.
    fn long(words: &[(usize, &str)]) -> String {
        (0..200)
            .map(|i| match words.iter().find(|(line, _)| *line == i) {
                Some((_, word)) => format!("line {i} {word} here\n\n"),
                None => format!("line {i}\n\n"),
            })
            .collect()
    }

    fn text(id: &str, role: &str, text: &str) -> RecordView {
        RecordView {
            text: text.into(),
            ..rec(id, role, 0)
        }
    }

    #[test]
    fn find_marks_matches_and_goes_to_each() {
        let mut output = "x\n".repeat(TEXT_LINES + 50);
        output.push_str("the Needle past the cut\n");
        let mut w = Window::new(
            vec![
                text("a", "user", "hello"),
                text(
                    "b",
                    "assistant",
                    &long(&[(3, "**needle**"), (150, "NEEDLE")]),
                ),
                text("c", "tool_use", "ls"),
                text("d", "tool_result", "nothing"),
                text("e", "tool_use", "cat"),
                text("f", "tool_result", &output),
                text("g", "assistant", "bye needle, bye"),
            ],
            None,
            "",
        );
        assert_eq!(w.settle(), vec![], "nothing is marked before a search");

        let current = |word: &str| (word.to_string(), true);
        w.convo.find_text("needle", 0);
        assert_eq!(w.convo.find.hits.len(), 4);
        assert_eq!(w.settle(), vec![current("needle")]);
        // The same message again, far below, which takes scrolling within it.
        let top = w.convo.view_top;
        w.convo.step_hit(1);
        assert_eq!(w.settle(), vec![current("NEEDLE")]);
        assert!(w.convo.view_top > top + 1000.0);
        // Folded away in a run of calls, beyond what an output shows at first.
        w.convo.step_hit(1);
        assert!(w.settle().contains(&current("Needle")));
        w.convo.step_hit(1);
        assert!(w.settle().contains(&current("needle")));

        // Another word: the marks move to it.
        w.convo.find_text("bye", 1);
        assert_eq!(w.settle(), vec![("bye".into(), false), current("bye")]);
        // No query, or no find bar: no marks.
        w.convo.find_text("", 0);
        assert_eq!(w.settle(), vec![]);
        w.convo.find_text("bye", 0);
        assert_eq!(w.settle().len(), 2);
        assert!(w.convo.close_find());
        assert_eq!(w.settle(), vec![]);
    }

    #[test]
    fn a_search_hit_opens_at_its_words() {
        let mut w = Window::new(
            vec![
                text("a", "user", &long(&[])),
                text("b", "assistant", &long(&[(120, "deploy"), (121, "prod")])),
            ],
            Some("b"),
            "Deploy prod",
        );
        let plain = |word: &str| (word.to_string(), false);
        assert_eq!(w.settle(), vec![plain("deploy"), plain("prod")]);
        // The search changes while the session is open, then ends.
        w.convo.highlight("prod");
        assert_eq!(w.settle(), vec![plain("prod")]);
        w.convo.highlight("");
        assert_eq!(w.settle(), vec![]);
        // Closing the find bar leaves nothing marked, the words of the search included.
        w.convo.highlight("prod");
        w.convo.find_text("prod", 0);
        assert_eq!(w.settle(), vec![("prod".into(), true)]);
        w.convo.close_find();
        assert_eq!(w.settle(), vec![]);
    }

    #[test]
    fn a_match_that_is_not_drawn_leaves_its_message_in_view() {
        let mut w = Window::new(
            vec![
                text("a", "user", &long(&[])),
                text(
                    "b",
                    "assistant",
                    "see [the page](https://example.com/needle)",
                ),
                text("c", "user", &long(&[])),
            ],
            None,
            "",
        );
        w.convo.find_text("needle", 0);
        assert_eq!(w.settle(), vec![]);
        // Its top, with a little room above.
        assert!((w.convo.view_top - (w.convo.heights[0] - 8.0)).abs() < 1.0);
    }

    #[test]
    fn more_records_keep_the_current_match() {
        let page = |offset: u32, records: Vec<RecordView>| Page {
            session_id: "s".into(),
            source_path: String::new(),
            offset,
            total: None,
            next_offset: None,
            records,
        };
        let mut w = Window::new(
            vec![text("a", "user", "needle needle"), text("b", "user", "x")],
            None,
            "",
        );
        w.convo.find_text("needle", 1);
        w.settle();
        w.convo.page(Ok(page(2, vec![text("c", "user", "needle")])));
        w.convo.search();
        assert_eq!((w.convo.find.at, w.convo.find.hits.len()), (1, 3));
        assert!(w.convo.scroll_to.is_none(), "the view stays");
    }
}
