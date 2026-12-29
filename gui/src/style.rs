//! Colours, names and time formats shared by the views.

use eframe::egui::Color32;
use jiff::{Timestamp, tz::TimeZone};

pub fn source_name(source: &str) -> &'static str {
    match source {
        "claude" => "Claude",
        "codex" => "Codex",
        "pi" => "Pi",
        "opencode" => "OpenCode",
        "grok" => "Grok",
        "antigravity" => "Antigravity",
        "gemini" => "Gemini CLI",
        "qwen" => "Qwen Code",
        "copilot" => "Copilot",
        "droid" => "Droid",
        "cursor" => "Cursor",
        "kimi" => "Kimi Code",
        "goose" => "Goose",
        "crush" => "Crush",
        "kilo" => "Kilo Code",
        "cline" => "Cline",
        "roo" => "Roo Code",
        "dsh" => "DeepSeek Harness",
        _ => "Agent",
    }
}

pub fn source_color(source: &str) -> Color32 {
    match source {
        "claude" => Color32::from_rgb(0xD9, 0x77, 0x57),
        "codex" => Color32::from_rgb(0x10, 0xA3, 0x7F),
        "pi" => Color32::from_rgb(0x8E, 0x6C, 0xEF),
        "opencode" => Color32::from_rgb(0x3B, 0x82, 0xF6),
        "grok" => Color32::from_rgb(0x9C, 0xA3, 0xAF),
        "antigravity" => Color32::from_rgb(0x42, 0x85, 0xF4),
        "gemini" => Color32::from_rgb(0x06, 0xB6, 0xD4),
        "qwen" => Color32::from_rgb(0x63, 0x66, 0xF1),
        "copilot" => Color32::from_rgb(0xA8, 0x55, 0xF7),
        "droid" => Color32::from_rgb(0xD9, 0x77, 0x06),
        "cursor" => Color32::from_rgb(0x64, 0x74, 0x8B),
        "kimi" => Color32::from_rgb(0xEC, 0x48, 0x99),
        "goose" => Color32::from_rgb(0x84, 0xCC, 0x16),
        "crush" => Color32::from_rgb(0xE1, 0x1D, 0x48),
        "kilo" => Color32::from_rgb(0xEA, 0xB3, 0x08),
        "cline" => Color32::from_rgb(0x14, 0xB8, 0xA6),
        "roo" => Color32::from_rgb(0xBE, 0x18, 0x5D),
        "dsh" => Color32::from_rgb(0x4D, 0x6B, 0xFE),
        _ => Color32::GRAY,
    }
}

pub fn kind_name(kind: &str) -> &str {
    match kind {
        "subagent" => "子 agent",
        "fork" => "分叉",
        "background" => "后台",
        "exec" => "exec",
        "guardian" => "审查",
        other => other,
    }
}

fn zoned(ms: i64) -> Option<jiff::Zoned> {
    Timestamp::from_millisecond(ms)
        .ok()
        .map(|ts| ts.to_zoned(TimeZone::system()))
}

/// `2026-11-26 10:32`.
pub fn when(ms: i64) -> String {
    sessift::timefmt::local_minute(ms)
}

/// `2026-11-26 10:32–11:05`, or with both dates when the session spans days.
pub fn span(start: Option<i64>, end: i64) -> String {
    let Some(start) = start.filter(|s| *s > 0 && *s < end) else {
        return when(end);
    };
    match (zoned(start), zoned(end)) {
        (Some(a), Some(b)) if a.date() == b.date() => {
            format!("{}–{}", when(start), b.strftime("%H:%M"))
        }
        _ => format!("{} – {}", when(start), when(end)),
    }
}

/// The time of day, with the date when it is not today.
pub fn clock(ms: i64) -> String {
    let (Some(t), Some(now)) = (zoned(ms), zoned(sessift::timefmt::now_ms())) else {
        return String::new();
    };
    if t.date() == now.date() {
        t.strftime("%H:%M").to_string()
    } else {
        t.strftime("%m-%d %H:%M").to_string()
    }
}

/// `刚才`, `5 分钟前`, `昨天 14:02`, `11-03`, `2025-11-03`.
pub fn relative(ms: i64) -> String {
    let now_ms = sessift::timefmt::now_ms();
    let (Some(t), Some(now)) = (zoned(ms), zoned(now_ms)) else {
        return String::new();
    };
    let minutes = (now_ms - ms) / 60_000;
    if minutes < 1 {
        "刚才".into()
    } else if minutes < 60 {
        format!("{minutes} 分钟前")
    } else if t.date() == now.date() {
        t.strftime("%H:%M").to_string()
    } else if now.date().yesterday().is_ok_and(|y| y == t.date()) {
        t.strftime("昨天 %H:%M").to_string()
    } else if t.year() == now.year() {
        t.strftime("%m-%d").to_string()
    } else {
        t.strftime("%Y-%m-%d").to_string()
    }
}

/// Terminal-style width: CJK characters count two.
pub fn display_width(s: &str) -> usize {
    sessift::text::display_width(s)
}
