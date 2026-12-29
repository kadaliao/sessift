//! Development recordings for the demo video: `SESSIFT_GUI_RECORD=<out.mp4>` with
//! `SESSIFT_GUI_SCRIPT=<file>` plays a script of pointer moves, clicks, scrolling, keys and
//! typing, and records every frame the app draws, at the pace it really draws them: a frame
//! that takes long shows up as a held frame in the video. Next to the video goes
//! `<out>.json`: the pointer and its cursor shape in every frame (the video has no mouse
//! pointer: the app draws none), how long each frame's UI code took, and when each session
//! finished loading.
//!
//! The script has one step per line, `<seconds> <command> <arguments>`, seconds counted from
//! the first frame; `#` starts a comment. Positions are in points of the window.
//!
//! ```text
//! 0.5  move 160 220 0.6        # glide to (160, 220) in 0.6 s
//! 1.2  click
//! 2.0  scroll 900 1.5          # 900 points down over 1.5 s
//! 3.0  zoom 2 0.5              # pinch out to twice the size in 0.5 s
//! 3.6  drag -200 80 0.4        # press, move by (-200, 80) in 0.4 s, release
//! 4.0  type 8 回滚              # 8 characters a second
//! 6.0  key F cmd               # ⌘F; also shift, alt, ctrl
//! 9.0  end
//! ```

use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, ColorImage, CursorIcon, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2,
    TouchPhase, Vec2, pos2, vec2,
};

const FPS: f64 = 60.0;

enum Step {
    Move { to: Pos2, secs: f64 },
    Click,
    Scroll { by: f32, secs: f64 },
    Zoom { factor: f32, secs: f64 },
    Drag { by: Vec2, secs: f64 },
    Type { per_sec: f64, text: Vec<char> },
    Key { key: Key, modifiers: Modifiers },
    End,
}

/// A step under way over several frames.
enum Running {
    Move {
        from: Pos2,
        to: Pos2,
        start: f64,
        secs: f64,
    },
    Scroll {
        by: f32,
        done: f32,
        start: f64,
        secs: f64,
    },
    /// A pinch: `done` is how much of the factor's logarithm has gone out.
    Zoom {
        factor: f32,
        done: f32,
        start: f64,
        secs: f64,
    },
    Drag {
        from: Pos2,
        by: Vec2,
        start: f64,
        secs: f64,
    },
    Type {
        per_sec: f64,
        text: Vec<char>,
        typed: usize,
        start: f64,
    },
}

pub struct Recorder {
    steps: Vec<(f64, Step)>,
    next: usize,
    running: Vec<Running>,
    release: Option<f64>,
    pointer: Pos2,
    start: Option<Instant>,
    end: Option<f64>,
    writer: Option<Writer>,
    log: Vec<String>,
    ui_times: Vec<Duration>,
    out: String,
    finished: bool,
}

impl Recorder {
    pub fn from_env() -> Option<Self> {
        let out = std::env::var("SESSIFT_GUI_RECORD").ok()?;
        let script = std::env::var("SESSIFT_GUI_SCRIPT").ok()?;
        let text = std::fs::read_to_string(&script)
            .unwrap_or_else(|err| panic!("cannot read {script}: {err}"));
        let mut steps = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            match parse(line) {
                Some(step) => steps.push(step),
                None => panic!("{script}:{}: cannot read {line:?}", n + 1),
            }
        }
        steps.sort_by(|a, b| a.0.total_cmp(&b.0));
        Some(Self {
            steps,
            next: 0,
            running: Vec::new(),
            release: None,
            pointer: pos2(-10.0, -10.0),
            start: None,
            end: None,
            writer: None,
            log: Vec::new(),
            ui_times: Vec::new(),
            out,
            finished: false,
        })
    }

    fn now(&self) -> f64 {
        self.start.map_or(0.0, |s| s.elapsed().as_secs_f64())
    }

    /// Before each frame: take the screenshot the last frame asked for, and add this frame's
    /// share of the script to its input.
    pub fn hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        // The window never becomes active (it must not take the user's keyboard), but text
        // fields only take keys in a focused window.
        input.focused = true;
        if self.finished {
            return;
        }
        input.events.retain(|e| {
            !matches!(
                e,
                Event::PointerMoved(_)
                    | Event::PointerButton { .. }
                    | Event::PointerGone
                    | Event::MouseWheel { .. }
                    | Event::WindowFocused(_)
            )
        });
        let shot = input.events.iter().find_map(|e| match e {
            Event::Screenshot { image, .. } => Some(image.clone()),
            _ => None,
        });
        let start = *self.start.get_or_insert_with(Instant::now);
        if let Some(image) = shot {
            let writer = self
                .writer
                .get_or_insert_with(|| Writer::start(&self.out, start, image.size));
            writer.frame(Instant::now(), image);
        }
        let t = self.now();
        if let Some(end) = self.end {
            if t >= end && !self.finished {
                self.finished = true;
                self.finish();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ctx.request_repaint();
            return;
        }
        let mods = Modifiers::NONE;
        if self.release.is_some_and(|at| t >= at) {
            self.release = None;
            input.events.push(Event::PointerButton {
                pos: self.pointer,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: mods,
            });
        }
        while self.next < self.steps.len() && self.steps[self.next].0 <= t {
            let (at, step) = &self.steps[self.next];
            let at = *at;
            self.next += 1;
            match step {
                Step::Move { to, secs } => self.running.push(Running::Move {
                    from: self.pointer,
                    to: *to,
                    start: at,
                    secs: *secs,
                }),
                Step::Click => {
                    input.events.push(Event::PointerButton {
                        pos: self.pointer,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: mods,
                    });
                    self.release = Some(t + 0.07);
                    self.log.push(format!("{{\"t\":{t:.4},\"click\":true}}"));
                }
                Step::Scroll { by, secs } => self.running.push(Running::Scroll {
                    by: *by,
                    done: 0.0,
                    start: at,
                    secs: *secs,
                }),
                Step::Zoom { factor, secs } => self.running.push(Running::Zoom {
                    factor: *factor,
                    done: 0.0,
                    start: at,
                    secs: *secs,
                }),
                Step::Drag { by, secs } => {
                    input.events.push(Event::PointerButton {
                        pos: self.pointer,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: mods,
                    });
                    self.running.push(Running::Drag {
                        from: self.pointer,
                        by: *by,
                        start: at,
                        secs: *secs,
                    });
                    self.log.push(format!("{{\"t\":{t:.4},\"drag\":true}}"));
                }
                Step::Type { per_sec, text } => self.running.push(Running::Type {
                    per_sec: *per_sec,
                    text: text.clone(),
                    typed: 0,
                    start: at,
                }),
                Step::Key { key, modifiers } => {
                    // Shortcuts read the frame's modifiers, not the event's.
                    input.modifiers = *modifiers;
                    for pressed in [true, false] {
                        input.events.push(Event::Key {
                            key: *key,
                            physical_key: Some(*key),
                            pressed,
                            repeat: false,
                            modifiers: *modifiers,
                        });
                    }
                    self.log.push(format!(
                        "{{\"t\":{t:.4},\"key\":\"{}\",\"mods\":\"{}\"}}",
                        key.name(),
                        mod_names(*modifiers)
                    ));
                }
                Step::End => self.end = Some(at),
            }
        }
        let pointer = &mut self.pointer;
        self.running.retain_mut(|run| match run {
            Running::Move {
                from,
                to,
                start,
                secs,
            } => {
                let k = ease(((t - *start) / secs.max(1e-6)).clamp(0.0, 1.0)) as f32;
                *pointer = *from + (*to - *from) * k;
                input.events.push(Event::PointerMoved(*pointer));
                k < 1.0
            }
            Running::Scroll {
                by,
                done,
                start,
                secs,
            } => {
                let k = ease(((t - *start) / secs.max(1e-6)).clamp(0.0, 1.0)) as f32;
                let step = *by * k - *done;
                *done += step;
                input.events.push(Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta: vec2(0.0, -step),
                    phase: TouchPhase::Move,
                    modifiers: Modifiers::NONE,
                });
                k < 1.0
            }
            Running::Zoom {
                factor,
                done,
                start,
                secs,
            } => {
                let k = ease(((t - *start) / secs.max(1e-6)).clamp(0.0, 1.0)) as f32;
                let step = factor.ln() * k - *done;
                *done += step;
                input.events.push(Event::Zoom(step.exp()));
                k < 1.0
            }
            Running::Drag {
                from,
                by,
                start,
                secs,
            } => {
                let k = ease(((t - *start) / secs.max(1e-6)).clamp(0.0, 1.0)) as f32;
                *pointer = *from + *by * k;
                input.events.push(Event::PointerMoved(*pointer));
                if k >= 1.0 {
                    input.events.push(Event::PointerButton {
                        pos: *pointer,
                        button: PointerButton::Primary,
                        pressed: false,
                        modifiers: mods,
                    });
                }
                k < 1.0
            }
            Running::Type {
                per_sec,
                text,
                typed,
                start,
            } => {
                let due = (((t - *start) * *per_sec).floor() as usize + 1).min(text.len());
                while *typed < due {
                    input.events.push(Event::Text(text[*typed].to_string()));
                    *typed += 1;
                }
                *typed < text.len()
            }
        });
        ctx.request_repaint();
    }

    /// After each frame: note the pointer and its cursor, and ask for this frame's pixels.
    pub fn after(&mut self, ctx: &egui::Context, ui_time: Option<Duration>) {
        if self.finished {
            return;
        }
        let t = self.now();
        let icon = ctx.output(|o| o.cursor_icon);
        self.log.push(format!(
            "{{\"t\":{t:.4},\"x\":{:.1},\"y\":{:.1},\"cursor\":\"{}\"}}",
            self.pointer.x,
            self.pointer.y,
            cursor_name(icon)
        ));
        if let Some(d) = ui_time {
            self.ui_times.push(d);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
    }

    /// A session finished loading: how many records, in how long.
    pub fn loaded(&mut self, records: usize, secs: f32) {
        let t = self.now();
        self.log.push(format!(
            "{{\"t\":{t:.4},\"loaded\":{records},\"secs\":{secs:.3}}}"
        ));
    }

    fn finish(&mut self) {
        let frames = self.writer.take().map(Writer::finish).unwrap_or(0);
        let mut times = std::mem::take(&mut self.ui_times);
        times.sort();
        let pct = |p: f64| {
            times
                .get(((times.len().max(1) - 1) as f64 * p) as usize)
                .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
        };
        let json = format!(
            "{{\"fps\":{FPS},\"frames\":{frames},\"ui_ms\":{{\"median\":{:.3},\"p95\":{:.3},\"max\":{:.3},\"count\":{}}},\"events\":[\n{}\n]}}\n",
            pct(0.5),
            pct(0.95),
            pct(1.0),
            times.len(),
            self.log.join(",\n")
        );
        let path = format!("{}.json", self.out.trim_end_matches(".mp4"));
        if let Err(err) = std::fs::write(&path, json) {
            eprintln!("cannot write {path}: {err}");
        }
        eprintln!(
            "recorded {frames} frames; ui median {:.2}ms p95 {:.2}ms max {:.2}ms",
            pct(0.5),
            pct(0.95),
            pct(1.0)
        );
    }
}

fn parse(line: &str) -> Option<(f64, Step)> {
    let mut words = line.split_whitespace();
    let at: f64 = words.next()?.parse().ok()?;
    let num = |w: Option<&str>| w.and_then(|w| w.parse::<f64>().ok());
    let step = match words.next()? {
        "move" => Step::Move {
            to: pos2(num(words.next())? as f32, num(words.next())? as f32),
            secs: num(words.next()).unwrap_or(0.4),
        },
        "click" => Step::Click,
        "zoom" => Step::Zoom {
            factor: num(words.next())? as f32,
            secs: num(words.next()).unwrap_or(0.4),
        },
        "drag" => Step::Drag {
            by: vec2(num(words.next())? as f32, num(words.next())? as f32),
            secs: num(words.next()).unwrap_or(0.4),
        },
        "scroll" => Step::Scroll {
            by: num(words.next())? as f32,
            secs: num(words.next()).unwrap_or(0.5),
        },
        "type" => {
            let per_sec = num(words.next())?;
            Step::Type {
                per_sec,
                text: words.collect::<Vec<_>>().join(" ").chars().collect(),
            }
        }
        "key" => {
            let key = Key::from_name(words.next()?)?;
            let mut modifiers = Modifiers::NONE;
            for m in words {
                match m {
                    "cmd" => modifiers |= Modifiers::COMMAND,
                    "shift" => modifiers |= Modifiers::SHIFT,
                    "alt" => modifiers |= Modifiers::ALT,
                    "ctrl" => modifiers |= Modifiers::CTRL,
                    _ => return None,
                }
            }
            Step::Key { key, modifiers }
        }
        "end" => Step::End,
        _ => return None,
    };
    Some((at, step))
}

/// Ease in and out, like a hand moving a mouse.
fn ease(k: f64) -> f64 {
    k * k * (3.0 - 2.0 * k)
}

fn mod_names(m: Modifiers) -> String {
    let mut out = Vec::new();
    if m.command {
        out.push("cmd");
    }
    if m.shift {
        out.push("shift");
    }
    if m.alt {
        out.push("alt");
    }
    if m.ctrl {
        out.push("ctrl");
    }
    out.join("+")
}

fn cursor_name(icon: CursorIcon) -> &'static str {
    match icon {
        CursorIcon::PointingHand => "hand",
        CursorIcon::Text => "text",
        CursorIcon::ResizeHorizontal | CursorIcon::ResizeColumn => "resize",
        CursorIcon::ZoomIn => "zoom-in",
        CursorIcon::Grab => "grab",
        CursorIcon::Grabbing => "grabbing",
        _ => "arrow",
    }
}

/// Feeds frames to ffmpeg at a steady 60 a second: each frame of the video shows the last
/// picture the app had drawn by then.
struct Writer {
    tx: SyncSender<(Instant, Arc<ColorImage>)>,
    thread: JoinHandle<u64>,
}

impl Writer {
    fn start(out: &str, start: Instant, size: [usize; 2]) -> Self {
        let (tx, rx) = sync_channel::<(Instant, Arc<ColorImage>)>(240);
        let out = out.to_string();
        let thread = std::thread::spawn(move || write_frames(&out, start, size, rx));
        Self { tx, thread }
    }

    fn frame(&self, at: Instant, image: Arc<ColorImage>) {
        let _ = self.tx.send((at, image));
    }

    fn finish(self) -> u64 {
        drop(self.tx);
        self.thread.join().unwrap_or(0)
    }
}

fn spawn_ffmpeg(out: &str, [w, h]: [usize; 2]) -> Child {
    Command::new("ffmpeg")
        .args([
            "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s",
        ])
        .arg(format!("{w}x{h}"))
        .args(["-framerate", "60", "-i", "-"])
        .args([
            "-c:v",
            "h264_videotoolbox",
            "-b:v",
            "60M",
            "-pix_fmt",
            "yuv420p",
        ])
        .args(["-color_range", "tv", "-colorspace", "bt709"])
        .arg(out)
        .stdin(Stdio::piped())
        .spawn()
        .expect("ffmpeg")
}

fn write_frames(
    out: &str,
    start: Instant,
    size: [usize; 2],
    rx: Receiver<(Instant, Arc<ColorImage>)>,
) -> u64 {
    let mut child = spawn_ffmpeg(out, size);
    let mut stdin = child.stdin.take().expect("stdin");
    let mut last: Option<Arc<ColorImage>> = None;
    let mut written: u64 = 0;
    let mut end = start;
    let mut broken = false;
    'frames: for (at, image) in rx {
        if image.size != size {
            continue;
        }
        end = at;
        // Frames before this picture came keep showing the one before it.
        let due = ((at - start).as_secs_f64() * FPS).ceil() as u64;
        let held = last.clone().unwrap_or_else(|| image.clone());
        while written < due {
            if stdin.write_all(held.as_raw()).is_err() {
                broken = true;
                break 'frames;
            }
            written += 1;
        }
        last = Some(image);
    }
    if let Some(last) = last.filter(|_| !broken) {
        let due = ((end - start).as_secs_f64() * FPS).ceil() as u64 + 1;
        while written < due {
            if stdin.write_all(last.as_raw()).is_err() {
                break;
            }
            written += 1;
        }
    }
    drop(stdin);
    let _ = child.wait();
    written
}
