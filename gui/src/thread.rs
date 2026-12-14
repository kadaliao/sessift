//! A session's records arranged for reading: messages one by one, and the tool calls between
//! two messages as one run, each call paired with its result.

use sessift::model::RecordView;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// A user, assistant or summary record.
    Message(usize),
    /// The tool calls between two messages, in order.
    Tools(Vec<Call>),
}

/// A tool call and its result, by record index. Either can be missing: a call still running
/// when the transcript ends, or a result whose call came before the records we have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Call {
    pub call: Option<usize>,
    pub result: Option<usize>,
}

impl Call {
    /// The first of its records; names the call in expand state.
    pub fn key(&self) -> usize {
        self.call.or(self.result).unwrap_or_default()
    }

    pub fn records(&self) -> impl Iterator<Item = usize> {
        self.call.into_iter().chain(self.result)
    }
}

impl Block {
    /// The first record of the block; names the block in expand state.
    pub fn key(&self) -> usize {
        match self {
            Block::Message(i) => *i,
            Block::Tools(calls) => calls.first().map(Call::key).unwrap_or_default(),
        }
    }

    pub fn records(&self) -> Vec<usize> {
        match self {
            Block::Message(i) => vec![*i],
            Block::Tools(calls) => calls.iter().flat_map(Call::records).collect(),
        }
    }
}

/// Arrange `records` (in session order) into blocks.
pub fn blocks(records: &[RecordView]) -> Vec<Block> {
    let mut out = Vec::new();
    let mut run: Vec<Call> = Vec::new();
    for (i, record) in records.iter().enumerate() {
        match record.role.as_str() {
            "tool_use" => run.push(Call {
                call: Some(i),
                result: None,
            }),
            "tool_result" => {
                // Parallel calls come first and their results after, in the same order; pair
                // each result with the oldest call of its tool still waiting.
                let waiting = run.iter().position(|c| {
                    c.result.is_none()
                        && c.call
                            .is_some_and(|k| same_tool(&records[k].tool_name, &record.tool_name))
                });
                match waiting {
                    Some(k) => run[k].result = Some(i),
                    None => run.push(Call {
                        call: None,
                        result: Some(i),
                    }),
                }
            }
            _ => {
                if !run.is_empty() {
                    out.push(Block::Tools(std::mem::take(&mut run)));
                }
                out.push(Block::Message(i));
            }
        }
    }
    if !run.is_empty() {
        out.push(Block::Tools(run));
    }
    out
}

fn same_tool(a: &Option<String>, b: &Option<String>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// `Bash ×5 · Read ×3 · Edit`: the tools of a run, most used first.
pub fn run_summary(records: &[RecordView], calls: &[Call]) -> String {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for call in calls {
        let name = tool_name(records, call);
        match counts.iter_mut().find(|(n, _)| *n == name) {
            Some((_, count)) => *count += 1,
            None => counts.push((name, 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1));
    counts
        .into_iter()
        .map(|(name, count)| {
            if count > 1 {
                format!("{name} ×{count}")
            } else {
                name
            }
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

pub fn tool_name(records: &[RecordView], call: &Call) -> String {
    call.records()
        .find_map(|i| records[i].tool_name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "工具".into())
}

/// The first non-empty line, at most `max` characters.
pub fn first_line(text: &str, max: usize) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    let mut out: String = line.chars().take(max).collect();
    if line.chars().count() > max || text.trim().lines().nth(1).is_some() {
        out.push('…');
    }
    out
}

/// What a call's input says first: a command rather than the comment describing it.
pub fn call_line(input: &str, max: usize) -> String {
    let mut lines = input.lines().map(str::trim).filter(|l| !l.is_empty());
    match (lines.next(), lines.next()) {
        (Some(first), Some(_)) if first.starts_with("# ") => {
            let rest = input.trim_start().split_once('\n').map_or("", |(_, r)| r);
            first_line(rest, max)
        }
        _ => first_line(input, max),
    }
}

/// The start of `text`: at most `lines` lines and `chars` characters.
pub fn head(text: &str, lines: usize, chars: usize) -> &str {
    let by_lines = text
        .match_indices('\n')
        .nth(lines.saturating_sub(1))
        .map_or(text.len(), |(i, _)| i);
    let by_chars = text
        .char_indices()
        .nth(chars)
        .map_or(text.len(), |(i, _)| i);
    &text[..by_lines.min(by_chars)]
}

/// A record as the window shows it: terminal escapes and carriage returns out, and the
/// `[image]` markers gone when the images themselves are there.
pub fn for_display(mut record: RecordView) -> RecordView {
    let mut text = clean(&record.text);
    if !record.images.is_empty() {
        text = text
            .lines()
            .filter(|l| l.trim() != "[image]")
            .collect::<Vec<_>>()
            .join("\n");
    }
    record.text = text;
    record
}

/// Drop ANSI escape sequences (colours, cursor moves, titles) and other control characters
/// except newlines and tabs. A carriage return keeps what was written after it, as a terminal
/// would show a progress line.
pub fn clean(text: &str) -> String {
    if !text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut line_start = 0;
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                // CSI: parameters, then one final byte in @..~.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC: up to BEL or ESC \.
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => out.truncate(line_start),
            '\n' => {
                out.push('\n');
                line_start = out.len();
            }
            '\t' => out.push('\t'),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

pub fn line_count(text: &str) -> usize {
    text.lines().count().max(usize::from(!text.is_empty()))
}

/// Whether a tool result reports a failure, by the conventions the sources share.
pub fn is_error(text: &str) -> bool {
    let t = text.trim_start();
    t.starts_with("Error") || t.starts_with("<tool_use_error>")
}

/// `text` in lower case, one character for each of its own, so that positions in the two match.
pub fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    text.chars().map(fold_char).collect()
}

pub fn fold_char(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// A piece of a session's text that a match can be in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// A record's text: a message, or the input or output of a tool call.
    Record(usize),
    /// The row naming a tool call, by [`Call::key`].
    Call(usize),
}

/// The `nth` match in a piece of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    pub place: Place,
    pub nth: usize,
}

/// A match of the find bar's query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub block: usize,
    pub spot: Spot,
    /// Bytes into the folded text: says whether it lies in a part not shown yet.
    pub at: usize,
}

/// Every match of `query` (case-insensitive) in the order the blocks show them. A tool call
/// can match by its name too.
pub fn find(records: &[RecordView], blocks: &[Block], query: &str) -> Vec<Hit> {
    let query = fold(query.trim());
    let mut out = Vec::new();
    if query.is_empty() {
        return out;
    }
    let mut add = |block: usize, place: Place, text: &str| {
        out.extend(
            fold(text)
                .match_indices(&query)
                .enumerate()
                .map(|(nth, (at, _))| Hit {
                    block,
                    spot: Spot { place, nth },
                    at,
                }),
        );
    };
    for (b, block) in blocks.iter().enumerate() {
        match block {
            Block::Message(i) => add(b, Place::Record(*i), &records[*i].text),
            Block::Tools(calls) => {
                for call in calls {
                    add(b, Place::Call(call.key()), &tool_name(records, call));
                    for r in call.records() {
                        add(b, Place::Record(r), &records[r].text);
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(role: &str, tool: Option<&str>, text: &str) -> RecordView {
        RecordView {
            record_id: String::new(),
            ts_ms: 0,
            role: role.into(),
            tool_name: tool.map(str::to_string),
            text: text.into(),
            total_chars: text.chars().count() as u64,
            truncated: false,
            images: Vec::new(),
        }
    }

    #[test]
    fn tool_calls_between_messages_form_one_run_with_results_paired() {
        let records = vec![
            rec("user", None, "看看测试"),
            rec("assistant", None, "好"),
            rec("tool_use", Some("Bash"), "cargo test"),
            rec("tool_use", Some("Read"), "src/a.rs"),
            rec("tool_use", Some("Bash"), "cargo fmt"),
            rec("tool_result", Some("Bash"), "ok"),
            rec("tool_result", Some("Read"), "fn a() {}"),
            rec("tool_result", Some("Bash"), "formatted"),
            rec("assistant", None, "都通过了"),
            rec("tool_result", None, "late result"),
        ];
        let blocks = blocks(&records);
        assert_eq!(
            blocks,
            vec![
                Block::Message(0),
                Block::Message(1),
                Block::Tools(vec![
                    Call {
                        call: Some(2),
                        result: Some(5)
                    },
                    Call {
                        call: Some(3),
                        result: Some(6)
                    },
                    Call {
                        call: Some(4),
                        result: Some(7)
                    },
                ]),
                Block::Message(8),
                Block::Tools(vec![Call {
                    call: None,
                    result: Some(9)
                }]),
            ]
        );
        let Block::Tools(calls) = &blocks[2] else {
            unreachable!()
        };
        assert_eq!(run_summary(&records, calls), "Bash ×2 · Read");
        assert_eq!(blocks[4].key(), 9);
    }

    #[test]
    fn find_lists_every_match_in_reading_order() {
        let records = vec![
            rec("user", None, "Deploy it, then deploy again"),
            rec("tool_use", Some("Bash"), "make deploy"),
            rec("tool_result", Some("Bash"), "DEPLOYED to prod"),
            rec("assistant", None, "部署完成：Déploy"),
        ];
        let blocks = blocks(&records);
        let found = |query: &str| -> Vec<(usize, Place, usize, usize)> {
            find(&records, &blocks, query)
                .into_iter()
                .map(|h| (h.block, h.spot.place, h.spot.nth, h.at))
                .collect()
        };
        assert_eq!(
            found(" deploy "),
            vec![
                (0, Place::Record(0), 0, 0),
                (0, Place::Record(0), 1, 16),
                (1, Place::Record(1), 0, 5),
                (1, Place::Record(2), 0, 0),
            ]
        );
        assert_eq!(found("bash"), vec![(1, Place::Call(1), 0, 0)]);
        assert_eq!(found("完成"), vec![(2, Place::Record(3), 0, 6)]);
        assert_eq!(found("DÉPLOY"), vec![(2, Place::Record(3), 0, 15)]);
        assert!(found("  ").is_empty());
    }

    #[test]
    fn folding_keeps_one_character_for_each() {
        assert_eq!(fold("ABC 部署"), "abc 部署");
        // Lower case of İ is two characters; only the first is kept.
        assert_eq!(fold("İX").chars().count(), 2);
    }

    #[test]
    fn display_text_is_clean() {
        assert_eq!(clean("plain\ttext\n"), "plain\ttext\n");
        assert_eq!(clean("\x1b[1;31merror\x1b[0m: x"), "error: x");
        assert_eq!(clean("\x1b]0;title\x07done"), "done");
        assert_eq!(clean("10%\r50%\r100%\nnext\r\n"), "100%\nnext\n");
        assert_eq!(clean("a\u{7}b"), "ab");
        let mut r = rec(
            "tool_result",
            Some("Read"),
            "Read image file: a.png\n[image]",
        );
        r.images.push(sessift::model::ImageInfo {
            media_type: "image/png".into(),
            bytes: 10,
        });
        assert_eq!(for_display(r).text, "Read image file: a.png");
        let r = rec("tool_result", Some("Bash"), "[image]");
        assert_eq!(
            for_display(r).text,
            "[image]",
            "kept without an image to show"
        );
    }

    #[test]
    fn heads_and_call_lines() {
        assert_eq!(head("a\nb\nc", 2, 100), "a\nb");
        assert_eq!(head("abcdef", 10, 3), "abc");
        assert_eq!(head("短文本", 10, 10), "短文本");
        assert_eq!(call_line("# 跑测试\ngo test ./...", 80), "go test ./...");
        assert_eq!(call_line("# only a comment", 80), "# only a comment");
        assert_eq!(call_line("src/a.rs", 80), "src/a.rs");
    }

    #[test]
    fn text_helpers() {
        assert_eq!(first_line("\n  cargo test\nmore", 40), "cargo test…");
        assert_eq!(first_line("abcdef", 3), "abc…");
        assert_eq!(first_line("one", 10), "one");
        assert_eq!(line_count(""), 0);
        assert_eq!(line_count("a"), 1);
        assert_eq!(line_count("a\nb\n"), 2);
        assert!(is_error("Error: exit code 1"));
        assert!(!is_error("no errors"));
    }
}
