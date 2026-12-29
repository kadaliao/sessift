//! The window: sessions (or search results) on the left, the open session on the right.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, CornerRadius, Frame, Key, Label, Layout, Margin, Rect, RichText,
    ScrollArea, Sense, Ui, UiBuilder, pos2, vec2,
};
use egui_commonmark::CommonMarkCache;
use egui_phosphor::regular as icon;
use sessift::config::LOCAL;
use sessift::model::{
    Filters, SearchHit, SearchRequest, SessionSummary, SessionsRequest, TimeRange,
};
use sessift::timefmt::now_ms;
use tokio::task::JoinHandle;

use crate::convo::{Convo, Cx, KeyScroll};
use crate::images::Images;
use crate::mac::{self, Palette};
use crate::service::{Event, Service, SessionKey};
use crate::style;

const SOURCES: &[&str] = &[
    "claude",
    "codex",
    "pi",
    "opencode",
    "grok",
    "antigravity",
    "gemini",
    "qwen",
    "copilot",
    "cursor",
    "droid",
    "kimi",
    "goose",
    "crush",
    "kilo",
    "cline",
    "roo",
    "dsh",
];
const LIST_PAGE: u32 = 100;
const SEARCH_LIMIT: u32 = 80;
/// Typing pauses this long before a search goes out.
const DEBOUNCE: Duration = Duration::from_millis(220);

#[derive(Clone)]
struct Row {
    key: SessionKey,
    source: String,
    title: String,
    project: String,
    last_ms: i64,
    messages: Option<u64>,
    kind: Option<String>,
    snippet: Option<String>,
    record_id: Option<String>,
    score: f32,
}

impl Row {
    fn session(machine: &str, s: SessionSummary) -> Self {
        Row {
            key: SessionKey {
                machine: machine.into(),
                session_id: s.session_id,
                source_path: s.source_path,
            },
            source: s.source,
            title: s.title.unwrap_or_default(),
            project: s.project,
            last_ms: s.last_ms,
            messages: s.message_count,
            kind: s.kind,
            snippet: None,
            record_id: None,
            score: 0.0,
        }
    }

    fn hit(machine: &str, h: SearchHit) -> Self {
        Row {
            key: SessionKey {
                machine: machine.into(),
                session_id: h.session_id,
                source_path: h.source_path,
            },
            source: h.source,
            title: h.title.unwrap_or_default(),
            project: h.project,
            last_ms: h.ts_ms,
            messages: None,
            kind: None,
            snippet: Some(h.snippet),
            record_id: Some(h.record_id),
            score: h.score,
        }
    }
}

#[derive(Default)]
struct List {
    generation: u64,
    /// The query the rows answer; empty for the session list.
    query: String,
    rows: Vec<Row>,
    pending: usize,
    errors: Vec<String>,
    offset: u32,
    /// Some machine returned a full page: there may be more.
    more: bool,
    /// The time filter's bound, fixed when the list starts over so that its pages agree.
    since_ms: Option<i64>,
    tasks: Vec<JoinHandle<()>>,
}

/// Development runs (`SESSIFT_GUI_SHOT=<png>`): open a session, optionally expand its tools,
/// go to the end or page through it all timing each frame (`SESSIFT_GUI_BENCH`), then save a
/// screenshot and quit. See gui/README.md.
struct Shot {
    path: String,
    query: Option<String>,
    row: usize,
    /// `machine/session_id`, opened directly.
    session: Option<SessionKey>,
    expand: bool,
    end: bool,
    /// Look for this in the session, and go to its match `find_at` (from 0).
    find: Option<String>,
    find_at: usize,
    /// Open the first image enlarged, or a sidebar menu (`machine`, `source`, `time`, `kind`).
    lightbox: bool,
    menu: Option<String>,
    bench: Option<Bench>,
    opened: Option<Instant>,
    ready_at: Option<Instant>,
    taken: bool,
    asked: Option<Instant>,
    close_at: Option<Instant>,
}

#[derive(Default)]
struct Bench {
    frames: Vec<Duration>,
    last_top: f32,
    still: u32,
}

impl Shot {
    fn from_env() -> Option<Self> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        Some(Shot {
            path: var("SESSIFT_GUI_SHOT")?,
            query: var("SESSIFT_GUI_QUERY"),
            row: var("SESSIFT_GUI_ROW")
                .and_then(|r| r.parse().ok())
                .unwrap_or(0),
            session: var("SESSIFT_GUI_OPEN").and_then(|v| {
                let (machine, session_id) = v.split_once('/')?;
                Some(SessionKey {
                    machine: machine.into(),
                    session_id: session_id.into(),
                    source_path: String::new(),
                })
            }),
            expand: var("SESSIFT_GUI_EXPAND").is_some(),
            end: var("SESSIFT_GUI_END").is_some(),
            find: var("SESSIFT_GUI_FIND"),
            find_at: var("SESSIFT_GUI_FIND_AT")
                .and_then(|n| n.parse().ok())
                .unwrap_or(0),
            lightbox: var("SESSIFT_GUI_LIGHTBOX").is_some(),
            menu: var("SESSIFT_GUI_MENU"),
            bench: var("SESSIFT_GUI_BENCH").map(|_| Bench::default()),
            opened: None,
            ready_at: None,
            taken: false,
            asked: None,
            close_at: None,
        })
    }
}

pub struct App {
    service: Service,
    machine: Option<String>,
    source: Option<&'static str>,
    range: TimeRange,
    agents: bool,
    query: String,
    typed_at: Option<Instant>,
    list: List,
    selected: Option<usize>,
    convo: Option<Convo>,
    loads: u64,
    images: Images,
    md: CommonMarkCache,
    focus_search: bool,
    /// Scroll the list to the selected row (it moved by keyboard).
    list_follow: bool,
    toast: Option<(String, Instant)>,
    shot: Option<Shot>,
    /// A scripted recording (SESSIFT_GUI_RECORD), and the load it waits on: (load number, opened).
    rec: Option<crate::record::Recorder>,
    rec_load: Option<(u64, Instant)>,
    /// How long the last frame's UI code took (development runs).
    frame_time: Option<Duration>,
    /// The window is see-through with the sidebar material behind it.
    vibrant: bool,
}

impl App {
    pub fn new(service: Service, vibrant: bool) -> Self {
        let shot = Shot::from_env();
        let mut app = Self {
            service,
            machine: None,
            source: None,
            range: TimeRange::All,
            agents: false,
            query: String::new(),
            typed_at: None,
            list: List::default(),
            selected: None,
            convo: None,
            loads: 0,
            images: Images::default(),
            md: CommonMarkCache::default(),
            focus_search: true,
            list_follow: false,
            toast: None,
            shot,
            rec: crate::record::Recorder::from_env(),
            rec_load: None,
            frame_time: None,
            vibrant,
        };
        if let Some(shot) = &app.shot {
            // Keystrokes meant for another app must not land in the search box.
            app.focus_search = false;
            if let Some(query) = shot.query.clone() {
                app.query = query;
            }
        }
        app.refresh();
        app
    }

    fn machines(&self) -> Vec<String> {
        match &self.machine {
            Some(m) => vec![m.clone()],
            None => self.service.machines().to_vec(),
        }
    }

    fn filters(&self) -> Filters {
        Filters {
            source: self.source.map(str::to_string),
            since_ms: self.list.since_ms,
            kind: Some(if self.agents { "all" } else { "conversation" }.into()),
            ..Filters::default()
        }
    }

    /// Ask again for the list (or the search results) from the top.
    fn refresh(&mut self) {
        for task in self.list.tasks.drain(..) {
            task.abort();
        }
        let generation = self.list.generation + 1;
        let machines = self.machines();
        let query = self.query.trim().to_string();
        self.list = List {
            generation,
            query: query.clone(),
            pending: machines.len(),
            since_ms: self.range.since_ms(now_ms()),
            ..List::default()
        };
        self.selected = None;
        if let Some(convo) = &mut self.convo {
            convo.highlight(&query);
        }
        self.list.tasks = if query.is_empty() {
            let req = SessionsRequest {
                limit: LIST_PAGE,
                offset: 0,
                filters: self.filters(),
                brief: false,
            };
            self.service.sessions(generation, &machines, req)
        } else {
            let req = SearchRequest {
                limit: SEARCH_LIMIT,
                snippet_chars: 180,
                filters: self.filters(),
                unique_sessions: true,
                prefix: true,
                ..SearchRequest::new(query)
            };
            self.service.search(generation, &machines, req)
        };
    }

    fn more(&mut self) {
        if !self.list.query.is_empty() || self.list.pending > 0 {
            return;
        }
        self.list.offset += LIST_PAGE;
        self.list.more = false;
        let machines = self.machines();
        self.list.pending = machines.len();
        let req = SessionsRequest {
            limit: LIST_PAGE,
            offset: self.list.offset,
            filters: self.filters(),
            brief: false,
        };
        let tasks = self.service.sessions(self.list.generation, &machines, req);
        self.list.tasks.extend(tasks);
    }

    fn open(&mut self, index: usize) {
        let Some(row) = self.list.rows.get(index).cloned() else {
            return;
        };
        self.selected = Some(index);
        if self
            .convo
            .as_ref()
            .is_some_and(|c| c.key == row.key && row.record_id.is_none())
        {
            return;
        }
        self.loads += 1;
        let task = self.service.open(self.loads, row.key.clone());
        let mut convo = Convo::new(
            self.loads,
            row.key,
            row.source,
            row.title,
            row.record_id,
            task,
        );
        convo.highlight(&self.list.query);
        self.convo = Some(convo);
        self.rec_load = Some((self.loads, Instant::now()));
    }

    fn events(&mut self) {
        while let Ok(event) = self.service.events.try_recv() {
            match event {
                Event::Sessions {
                    generation,
                    machine,
                    result,
                } if generation == self.list.generation => {
                    self.list.pending = self.list.pending.saturating_sub(1);
                    match result {
                        Ok(sessions) => {
                            self.list.more |= sessions.len() as u32 >= LIST_PAGE;
                            self.list
                                .rows
                                .extend(sessions.into_iter().map(|s| Row::session(&machine, s)));
                            self.sort_rows();
                        }
                        Err(err) => self.list.errors.push(err),
                    }
                }
                Event::Hits {
                    generation,
                    machine,
                    result,
                } if generation == self.list.generation => {
                    self.list.pending = self.list.pending.saturating_sub(1);
                    match result {
                        Ok(hits) => {
                            self.list
                                .rows
                                .extend(hits.into_iter().map(|h| Row::hit(&machine, h)));
                            self.sort_rows();
                        }
                        Err(err) => self.list.errors.push(err),
                    }
                }
                Event::Sessions { .. } | Event::Hits { .. } => {}
                Event::Summary { load, summary } => {
                    if let Some(convo) = self.convo.as_mut().filter(|c| c.load == load) {
                        if let Some(summary) = &summary {
                            convo.source = summary.source.clone();
                            if convo.title.is_empty()
                                && let Some(title) = &summary.title
                            {
                                convo.title = title.clone();
                            }
                        }
                        convo.summary = summary;
                    }
                }
                Event::Page { load, result } => {
                    if let Some(convo) = self.convo.as_mut().filter(|c| c.load == load) {
                        convo.page(result);
                    }
                }
                Event::Full {
                    load,
                    index,
                    result,
                } => {
                    if let Some(convo) = self.convo.as_mut().filter(|c| c.load == load) {
                        convo.full(index, result);
                    }
                }
                Event::Image { key, result } => self.images.arrived(key, result),
            }
        }
    }

    fn sort_rows(&mut self) {
        let selected = self
            .selected
            .and_then(|i| self.list.rows.get(i))
            .map(|r| r.key.clone());
        if self.list.query.is_empty() {
            self.list.rows.sort_by(|a, b| b.last_ms.cmp(&a.last_ms));
        } else {
            self.list
                .rows
                .sort_by(|a, b| b.score.total_cmp(&a.score).then(b.last_ms.cmp(&a.last_ms)));
        }
        self.selected = selected.and_then(|k| self.list.rows.iter().position(|r| r.key == k));
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let (find, search, escape, reload) = ctx.input(|i| {
            (
                i.modifiers.command && i.key_pressed(Key::F),
                i.modifiers.command && (i.key_pressed(Key::K) || i.key_pressed(Key::L)),
                i.key_pressed(Key::Escape),
                i.modifiers.command && i.key_pressed(Key::R),
            )
        });
        if find && let Some(convo) = &mut self.convo {
            convo.open_find();
        }
        if search {
            self.focus_search = true;
        }
        if reload {
            self.refresh();
        }
        if escape && self.images.lightbox.is_none() {
            let closed = self.convo.as_mut().is_some_and(Convo::close_find);
            if !closed && !self.query.is_empty() {
                self.query.clear();
                self.typed_at = None;
                self.refresh();
            }
        }
        // With an image enlarged, the arrows step through the session's images and the other
        // keys wait (Space closes the image).
        if self.images.lightbox.is_some() {
            let by = ctx.input(|i| {
                if i.modifiers.command {
                    0
                } else if i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::ArrowLeft) {
                    -1
                } else if i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::ArrowRight) {
                    1
                } else {
                    0
                }
            });
            self.step_image(by);
            return;
        }
        // ↑/↓ walk the list while no text field has the keyboard (the search box hands them
        // over itself); paging keys scroll the session.
        if !ctx.egui_wants_keyboard_input() {
            let (up, down) = ctx.input(|i| {
                (
                    i.key_pressed(Key::ArrowUp) && !i.modifiers.command,
                    i.key_pressed(Key::ArrowDown) && !i.modifiers.command,
                )
            });
            self.step(up, down);
            let scroll = ctx.input(|i| {
                let shift = i.modifiers.shift;
                if i.key_pressed(Key::PageDown) || (i.key_pressed(Key::Space) && !shift) {
                    Some(KeyScroll::Page(1.0))
                } else if i.key_pressed(Key::PageUp) || (i.key_pressed(Key::Space) && shift) {
                    Some(KeyScroll::Page(-1.0))
                } else if i.key_pressed(Key::Home)
                    || (i.modifiers.command && i.key_pressed(Key::ArrowUp))
                {
                    Some(KeyScroll::Start)
                } else if i.key_pressed(Key::End)
                    || (i.modifiers.command && i.key_pressed(Key::ArrowDown))
                {
                    Some(KeyScroll::End)
                } else {
                    None
                }
            });
            if let (Some(scroll), Some(convo)) = (scroll, &mut self.convo) {
                convo.key_scroll(scroll);
            }
        }
    }

    /// Show the image `by` steps from the enlarged one, among the session's.
    fn step_image(&mut self, by: isize) {
        if by == 0 {
            return;
        }
        let (Some(open), Some(convo)) = (&self.images.lightbox, &mut self.convo) else {
            return;
        };
        if let Some(next) = convo.step_image(open, by) {
            self.images.want(&self.service, &next);
            self.images.lightbox = Some(next);
        }
    }

    fn step(&mut self, up: bool, down: bool) {
        if self.list.rows.is_empty() || !(up || down) {
            return;
        }
        let next = match (self.selected, down) {
            (None, _) => 0,
            (Some(i), true) => (i + 1).min(self.list.rows.len() - 1),
            (Some(i), false) => i.saturating_sub(1),
        };
        if Some(next) != self.selected {
            self.open(next);
            self.list_follow = true;
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui);
        let full = ui.max_rect();
        // Top bar: the traffic lights on the left, refresh on the right.
        let bar = Rect::from_min_size(full.min, vec2(full.width(), mac::TOOLBAR));
        mac::drag_area(ui, bar, "sidebar");
        ui.scope_builder(
            UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    pos2(bar.left() + mac::TRAFFIC_LIGHTS, bar.top()),
                    pos2(bar.right() - 10.0, bar.top() + mac::TITLEBAR),
                ))
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                if self.list.pending > 0 {
                    ui.add_space(8.0);
                    ui.add(egui::Spinner::new().size(14.0).color(p.secondary));
                } else if mac::icon_button(ui, icon::ARROW_CLOCKWISE, "刷新（⌘R）", false).clicked()
                {
                    self.refresh();
                }
            },
        );
        ui.allocate_rect(bar, Sense::hover());

        Frame::new()
            .inner_margin(Margin::symmetric(12, 0))
            .show(ui, |ui| {
                let edit = mac::search_field(ui, &mut self.query, "搜索全部会话", "search");
                if std::mem::take(&mut self.focus_search) {
                    edit.request_focus();
                }
                if edit.changed() {
                    self.typed_at = Some(Instant::now());
                }
                if edit.has_focus() && self.images.lightbox.is_none() {
                    let (up, down) =
                        ui.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown)));
                    self.step(up, down);
                }
                if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    if self.typed_at.take().is_some() || self.query.trim() != self.list.query {
                        self.refresh();
                    }
                    if self.selected.is_none() && !self.list.rows.is_empty() {
                        self.open(0);
                    }
                }
                ui.add_space(6.0);
                // Four menus fit a wide sidebar; a narrow one wraps them.
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
                    let mut changed = false;
                    let mut machines = vec![(None, "全部机器".to_string())];
                    for m in self.service.machines() {
                        let name = if m == LOCAL {
                            "本机".to_string()
                        } else {
                            m.clone()
                        };
                        machines.push((Some(m.clone()), name));
                    }
                    let label = machines
                        .iter()
                        .find(|(m, _)| *m == self.machine)
                        .map(|(_, n)| n.clone())
                        .unwrap_or_default();
                    changed |= mac::pull_down(ui, "machine", &label, &mut self.machine, &machines);
                    let mut sources = vec![(None, "全部来源".to_string())];
                    sources.extend(
                        SOURCES
                            .iter()
                            .map(|s| (Some(*s), style::source_name(s).to_string())),
                    );
                    let label = self.source.map_or("全部来源", style::source_name);
                    changed |= mac::pull_down(ui, "source", label, &mut self.source, &sources);
                    let ranges: Vec<_> = TimeRange::CHOICES
                        .iter()
                        .map(|r| (*r, r.label().to_string()))
                        .collect();
                    let label = self.range.label();
                    changed |= mac::pull_down(ui, "time", label, &mut self.range, &ranges);
                    let kinds = [
                        (false, "只看对话".to_string()),
                        (true, "包括子 agent".to_string()),
                    ];
                    let label = if self.agents {
                        "包括子 agent"
                    } else {
                        "只看对话"
                    };
                    changed |= mac::pull_down(ui, "kind", label, &mut self.agents, &kinds);
                    if changed {
                        self.refresh();
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let title = if self.list.query.is_empty() {
                        "最近"
                    } else {
                        "搜索结果"
                    };
                    mac::section(ui, title);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(self.list.rows.len().to_string())
                                .size(11.0)
                                .color(p.secondary),
                        );
                    });
                });
                for err in &self.list.errors {
                    ui.add(Label::new(RichText::new(err).size(11.0).color(p.red)).wrap());
                }
            });
        ui.add_space(2.0);

        let mut clicked = None;
        let selected = self.selected;
        let show_machine = self.service.machines().len() > 1;
        let focused = ui.input(|i| i.viewport().focused.unwrap_or(true));
        let mut more = false;
        ScrollArea::vertical()
            .id_salt(("list", self.list.generation))
            .auto_shrink(false)
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin::symmetric(8, 0))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let n = self.list.rows.len();
                        for (i, row) in self.list.rows.iter().enumerate() {
                            let state = RowState {
                                selected: selected == Some(i),
                                focused,
                                // No line next to a selected row, nor after the last.
                                line: i + 1 < n && selected != Some(i) && selected != Some(i + 1),
                            };
                            let response = list_row(ui, row, state, show_machine);
                            if response.clicked() {
                                clicked = Some(i);
                            }
                            if state.selected && self.list_follow {
                                response.scroll_to_me(None);
                            }
                        }
                        if self.list.more && self.list.query.is_empty() {
                            ui.add_space(8.0);
                            ui.vertical_centered(|ui| {
                                more = ui.button("加载更多").clicked();
                            });
                            ui.add_space(8.0);
                        }
                        if self.list.rows.is_empty() && self.list.pending == 0 {
                            ui.add_space(30.0);
                            ui.vertical_centered(|ui| {
                                let text = if self.list.query.is_empty() {
                                    "没有会话"
                                } else {
                                    "没有找到"
                                };
                                ui.label(RichText::new(text).color(p.secondary));
                            });
                        }
                    });
            });
        self.list_follow = false;
        if let Some(i) = clicked {
            self.open(i);
        }
        if more {
            self.more();
        }
    }

    fn screenshot(&mut self, ctx: &egui::Context, frame_time: Option<Duration>) {
        let Some(shot) = &mut self.shot else { return };
        ctx.request_repaint_after(Duration::from_millis(50));
        if shot.opened.is_none() {
            if let Some(key) = shot.session.clone() {
                shot.opened = Some(Instant::now());
                self.loads += 1;
                let task = self.service.open(self.loads, key.clone());
                self.convo = Some(Convo::new(
                    self.loads,
                    key,
                    "claude".into(),
                    String::new(),
                    None,
                    task,
                ));
            } else if self.list.pending == 0 && !self.list.rows.is_empty() {
                shot.opened = Some(Instant::now());
                let row = shot.row.min(self.list.rows.len() - 1);
                self.open(row);
            }
            return;
        }
        let Some(convo) = &mut self.convo else { return };
        if shot.ready_at.is_none() && !convo.loading {
            let opened = shot.opened.expect("opened");
            eprintln!(
                "loaded {} records in {:.2}s",
                convo.records.len(),
                opened.elapsed().as_secs_f32()
            );
            if shot.expand {
                convo.expand_all();
            }
            if shot.end {
                convo.scroll_to_end();
            }
            if let Some(find) = &shot.find {
                convo.find_text(find, shot.find_at);
            }
            shot.ready_at = Some(Instant::now());
        }
        let Some(ready_at) = shot.ready_at else {
            return;
        };
        if let Some(menu) = shot.menu.take() {
            ctx.data_mut(|d| d.insert_temp(egui::Id::new("open_menu"), menu));
        }
        if shot.lightbox && self.images.lightbox.is_none() {
            self.images.lightbox = self.images.first_ready();
        }
        if let Some(bench) = &mut shot.bench {
            // Page down every frame until the view stops moving.
            if let Some(t) = frame_time {
                bench.frames.push(t);
            }
            let top = convo.view_top();
            bench.still = if (top - bench.last_top).abs() < 1.0 {
                bench.still + 1
            } else {
                0
            };
            bench.last_top = top;
            if bench.still < 30 {
                convo.key_scroll(KeyScroll::Page(1.0));
                return;
            }
            if !shot.taken {
                let mut frames = std::mem::take(&mut bench.frames);
                frames.sort();
                let pct = |p: f32| frames[((frames.len() - 1) as f32 * p) as usize];
                eprintln!(
                    "{} frames over {:.0}px: median {:?}, p95 {:?}, max {:?}",
                    frames.len(),
                    top,
                    pct(0.5),
                    pct(0.95),
                    frames.last().copied().unwrap_or_default()
                );
            }
        } else if ready_at.elapsed() < Duration::from_millis(2500) {
            return;
        }
        // Ask again until a screenshot comes (none does while the window is covered).
        if shot.close_at.is_none()
            && shot
                .asked
                .is_none_or(|at| at.elapsed() > Duration::from_secs(2))
        {
            shot.taken = true;
            shot.asked = Some(Instant::now());
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        let image = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(image) = image {
            let [w, h] = image.size;
            let bytes: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_array()).collect();
            if let Some(buffer) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                let _ = buffer.save(&shot.path);
            }
            // With SESSIFT_GUI_HOLD=<seconds>, stay up a while for a screen capture of the
            // real window (title bar and all), and say where it is.
            let hold = std::env::var("SESSIFT_GUI_HOLD")
                .ok()
                .and_then(|v| v.parse::<u64>().ok());
            if let Some(rect) = ctx.input(|i| i.viewport().outer_rect) {
                eprintln!(
                    "window {} {} {} {}",
                    rect.left(),
                    rect.top(),
                    rect.width(),
                    rect.height()
                );
            }
            shot.close_at = Some(Instant::now() + Duration::from_secs(hold.unwrap_or(0)));
        }
        if shot.close_at.is_some_and(|at| Instant::now() >= at) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

impl eframe::App for App {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if self.vibrant {
            [0.0; 4]
        } else {
            visuals.panel_fill.to_normalized_gamma_f32()
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.events();
        if let Some(at) = self.typed_at {
            let left = DEBOUNCE.saturating_sub(at.elapsed());
            if left.is_zero() {
                self.typed_at = None;
                if self.query.trim() != self.list.query {
                    self.refresh();
                }
            } else {
                ctx.request_repaint_after(left);
            }
        }
        self.shortcuts(ctx);
        let frame_time = self.frame_time.take();
        if let Some(rec) = &mut self.rec
            && let (Some((load, at)), Some(convo)) = (self.rec_load, &self.convo)
            && convo.load == load
            && !convo.loading
        {
            rec.loaded(convo.records.len(), at.elapsed().as_secs_f32());
            self.rec_load = None;
        }
        self.screenshot(ctx, frame_time);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if let Some(rec) = &mut self.rec {
            rec.hook(ctx, raw_input);
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let started = Instant::now();
        self.draw(ui);
        self.frame_time = Some(started.elapsed());
        // After drawing, when the frame's cursor is known (`logic` runs before `ui`).
        if let Some(rec) = &mut self.rec {
            rec.after(ui.ctx(), self.frame_time);
        }
    }
}

impl App {
    fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let p = Palette::of(ui);
        egui::Panel::left("sessions")
            .resizable(true)
            .default_size(330.0)
            .size_range(260.0..=560.0)
            .frame(Frame::new().fill(if self.vibrant {
                Color32::TRANSPARENT
            } else {
                p.sidebar
            }))
            .show(ui, |ui| self.sidebar(ui));
        egui::CentralPanel::default()
            .frame(Frame::new().fill(p.content))
            .show(ui, |ui| {
                let Self {
                    convo,
                    service,
                    images,
                    md,
                    toast,
                    ..
                } = self;
                match convo {
                    Some(convo) => {
                        let mut cx = Cx {
                            service,
                            images,
                            md,
                            toast,
                        };
                        convo.show(ui, &mut cx);
                    }
                    None => {
                        let full = ui.max_rect();
                        mac::drag_area(
                            ui,
                            Rect::from_min_size(full.min, vec2(full.width(), mac::TOOLBAR)),
                            "empty",
                        );
                        ui.centered_and_justified(|ui| {
                            ui.label(
                                RichText::new(format!("{}\n选择一个会话", icon::CHAT_CIRCLE_TEXT))
                                    .size(15.0)
                                    .color(p.tertiary),
                            );
                        });
                    }
                }
            });
        let position = self.images.lightbox.as_ref().and_then(|key| {
            self.convo
                .as_ref()
                .and_then(|convo| convo.image_position(key))
        });
        let step = self.images.lightbox(&ctx, &self.service, position);
        self.step_image(step);
        if let Some((text, at)) = &self.toast {
            if at.elapsed() < Duration::from_millis(1600) {
                // A HUD, as macOS shows for copy and volume.
                egui::Area::new(egui::Id::new("toast"))
                    .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -36.0))
                    .order(egui::Order::Tooltip)
                    .interactable(false)
                    .show(&ctx, |ui| {
                        Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(40, 40, 42, 230))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(16, 9))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!("{}  {text}", icon::CHECK))
                                        .color(Color32::WHITE),
                                );
                            });
                    });
                ctx.request_repaint_after(Duration::from_millis(200));
            } else {
                self.toast = None;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct RowState {
    selected: bool,
    /// The window has the keyboard: a selected row is drawn in the accent colour, else grey.
    focused: bool,
    /// A hairline under the row.
    line: bool,
}

/// A row as in Mail's message list: title and time, then where it is from, then the match.
fn list_row(ui: &mut Ui, row: &Row, state: RowState, show_machine: bool) -> egui::Response {
    let p = Palette::of(ui);
    let accent = state.selected && state.focused;
    let (title_color, meta_color) = if accent {
        (p.on_accent(), p.on_accent().gamma_multiply(0.82))
    } else {
        (p.text, p.secondary)
    };
    let background = ui.painter().add(egui::Shape::Noop);
    let response = Frame::new()
        .inner_margin(Margin {
            left: 10,
            right: 10,
            top: 8,
            bottom: 9,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 3.0;
            let title = if row.title.is_empty() {
                "（无标题）"
            } else {
                &row.title
            };
            egui::containers::Sides::new()
                .shrink_left()
                .truncate()
                .show(
                    ui,
                    |ui| {
                        ui.add(
                            Label::new(mac::semibold(title, 13.0).color(title_color))
                                .truncate()
                                .selectable(false),
                        );
                    },
                    |ui| {
                        ui.label(
                            RichText::new(style::relative(row.last_ms))
                                .size(11.0)
                                .color(meta_color),
                        );
                    },
                );
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (dot, _) = ui.allocate_exact_size(vec2(7.0, 12.0), Sense::hover());
                let color = if accent {
                    p.on_accent()
                } else {
                    style::source_color(&row.source)
                };
                ui.painter().circle_filled(dot.center(), 3.5, color);
                let mut meta = vec![style::source_name(&row.source).to_string()];
                if show_machine {
                    meta.push(if row.key.machine == LOCAL {
                        "本机".into()
                    } else {
                        row.key.machine.clone()
                    });
                }
                if let Some(kind) = row.kind.as_deref().filter(|k| *k != "main") {
                    meta.push(style::kind_name(kind).into());
                }
                if !row.project.is_empty() {
                    meta.push(row.project.clone());
                }
                if let Some(n) = row.messages {
                    meta.push(format!("{n} 条"));
                }
                ui.add(
                    Label::new(RichText::new(meta.join(" · ")).size(11.0).color(meta_color))
                        .truncate()
                        .selectable(false),
                );
            });
            if let Some(snippet) = &row.snippet {
                let flat: String = snippet.split_whitespace().collect::<Vec<_>>().join(" ");
                let mut job = egui::text::LayoutJob::single_section(
                    flat,
                    egui::TextFormat::simple(egui::FontId::proportional(12.0), meta_color),
                );
                job.wrap = egui::text::TextWrapping {
                    max_rows: 2,
                    max_width: ui.available_width(),
                    break_anywhere: true,
                    overflow_character: Some('…'),
                };
                ui.add(Label::new(job).selectable(false));
            }
        })
        .response
        .interact(Sense::click());
    let rect = response.rect;
    if state.selected {
        let fill = if accent {
            p.accent
        } else if p.dark {
            Color32::from_rgb(0x46, 0x46, 0x48)
        } else {
            Color32::from_rgb(0xDC, 0xDC, 0xDE)
        };
        ui.painter().set(
            background,
            egui::Shape::rect_filled(rect, CornerRadius::same(7), fill),
        );
    } else if state.line {
        ui.painter().hline(
            rect.left() + 10.0..=rect.right() - 10.0,
            rect.bottom(),
            egui::Stroke::new(1.0, p.separator),
        );
    }
    response
}
