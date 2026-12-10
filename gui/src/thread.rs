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

/// Blocks holding `query` (case-insensitive), in order, with the call it is in for tool runs.
pub fn find(records: &[RecordView], blocks: &[Block], query: &str) -> Vec<(usize, Option<usize>)> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let has = |i: usize| records[i].text.to_lowercase().contains(&query);
    let mut out = Vec::new();
    for (b, block) in blocks.iter().enumerate() {
        match block {
            Block::Message(i) => {
                if has(*i) {
                    out.push((b, None));
                }
            }
            Block::Tools(calls) => {
                for call in calls {
                    let named = tool_name(records, call).to_lowercase().contains(&query);
                    if named || call.records().any(has) {
                        out.push((b, Some(call.key())));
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
    fn find_points_into_tool_runs() {
        let records = vec![
            rec("user", None, "Deploy it"),
            rec("tool_use", Some("Bash"), "make deploy"),
            rec("tool_result", Some("Bash"), "DEPLOYED to prod"),
            rec("assistant", None, "done"),
        ];
        let blocks = blocks(&records);
        assert_eq!(
            find(&records, &blocks, "deploy"),
            vec![(0, None), (1, Some(1))]
        );
        assert_eq!(find(&records, &blocks, "bash"), vec![(1, Some(1))]);
        assert!(find(&records, &blocks, "  ").is_empty());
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
