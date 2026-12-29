//! Query backends. The wire protocol and CLI only see `crate::model` types; a backend turns
//! requests into results however it likes: our own index (`native`), or a deterministic
//! fixture backend for tests.

pub mod fixture;
pub mod native;

use std::path::PathBuf;

use anyhow::{Result, bail};

use crate::config::{BackendConfig, BackendKind};
use crate::model::{BackendInfo, IMAGE_BASE64_MAX};
use crate::proto::{CallError, ErrorCode, Op, Reply};
use crate::text;

pub enum Backend {
    Fixture(fixture::FixtureBackend),
    Native(native::NativeBackend),
}

impl Backend {
    /// `SESSIFT_FIXTURE` overrides the configured backend; tests use it to give each fake
    /// machine its own data.
    pub fn from_config(config: &BackendConfig) -> Result<Self> {
        if let Some(path) = std::env::var_os("SESSIFT_FIXTURE").filter(|v| !v.is_empty()) {
            return Ok(Backend::Fixture(fixture::FixtureBackend::load(
                &PathBuf::from(path),
            )?));
        }
        match config.kind {
            BackendKind::Memex => bail!(
                "the memex backend has been removed; set `kind = \"native\"` under [backend] \
                 in the config (or delete the line)"
            ),
            BackendKind::Fixture => {
                let Some(path) = &config.fixture else {
                    bail!("backend.kind = \"fixture\" needs backend.fixture");
                };
                Ok(Backend::Fixture(fixture::FixtureBackend::load(path)?))
            }
            BackendKind::Native => Ok(Backend::Native(native::NativeBackend::from_config(config)?)),
        }
    }

    pub async fn info(&self) -> BackendInfo {
        match self {
            Backend::Fixture(backend) => backend.info(),
            Backend::Native(backend) => backend.info().await,
        }
    }

    /// Run a data operation. Validates the request and enforces response bounds no matter
    /// what the backend returned, so a misbehaving backend cannot blow up a slow link.
    pub async fn execute(&self, op: &Op) -> Result<Reply, CallError> {
        let bad = |message: String| CallError::new(ErrorCode::BadRequest, message);
        let failed = |err: anyhow::Error| CallError::new(ErrorCode::Backend, format!("{err:#}"));
        match op {
            Op::Search(req) => {
                req.validate().map_err(bad)?;
                let mut hits = match self {
                    Backend::Fixture(b) => b.search(req).await,
                    Backend::Native(b) => b.search(req).await,
                }
                .map_err(failed)?;
                if req.unique_sessions {
                    // Backends return hits best first; keep each session's first.
                    let mut seen = std::collections::HashSet::new();
                    hits.retain(|h| seen.insert((h.source.clone(), h.session_id.clone())));
                }
                hits.truncate(req.limit as usize);
                for hit in &mut hits {
                    let (snippet, cut) =
                        text::truncate_chars(&hit.snippet, req.snippet_chars as usize);
                    hit.snippet = if cut {
                        format!("{snippet}…")
                    } else {
                        snippet
                    };
                }
                Ok(Reply::Search { hits })
            }
            Op::Sessions(req) => {
                req.validate().map_err(bad)?;
                let mut sessions = match self {
                    Backend::Fixture(b) => b.sessions(req).await,
                    Backend::Native(b) => b.sessions(req).await,
                }
                .map_err(failed)?;
                sessions.truncate(req.limit as usize);
                for session in &mut sessions {
                    if let Some(title) = &session.title {
                        session.title = Some(text::truncate_chars(title, 200).0);
                    }
                    if req.brief {
                        session.cwd = None;
                        session.resume_cmd = None;
                        session.kind = None;
                        session.started_ms = None;
                    }
                }
                Ok(Reply::Sessions { sessions })
            }
            Op::Read(req) => {
                req.validate().map_err(bad)?;
                let mut page = match self {
                    Backend::Fixture(b) => b.read(req).await,
                    Backend::Native(b) => b.read(req).await,
                }
                .map_err(failed)?;
                page.records.truncate(req.limit as usize);
                if let Some(cap) = req.tool_chars {
                    text::cap_tools(&mut page.records, cap as usize);
                }
                if let Some(cap) = req.record_chars {
                    text::cap_records(&mut page.records, cap as usize);
                }
                let kept = text::fit_page(&mut page.records, req.max_chars as usize);
                if kept < page.records.len() {
                    page.records.truncate(kept);
                    page.next_offset = Some(page.offset + kept as u32);
                }
                Ok(Reply::Page(page))
            }
            Op::Context(req) => {
                req.validate().map_err(bad)?;
                let mut page = match self {
                    Backend::Fixture(b) => b.context(req).await,
                    Backend::Native(b) => b.context(req).await,
                }
                .map_err(failed)?;
                let side = (req.before + req.after + 1) as usize;
                page.records.truncate(side);
                if let Some(cap) = req.tool_chars {
                    text::cap_tools(&mut page.records, cap as usize);
                }
                // The anchor gets the budget first, then its neighbours, nearest first.
                let anchor = page
                    .records
                    .iter()
                    .position(|r| r.record_id == req.record_id)
                    .unwrap_or(0);
                let keep = text::budget_around(&mut page.records, anchor, req.max_chars as usize);
                page.records.truncate(keep.end);
                page.records.drain(..keep.start);
                page.offset += keep.start as u32;
                let end = page.offset + page.records.len() as u32;
                page.next_offset = page.total.filter(|total| end < *total).map(|_| end);
                Ok(Reply::Page(page))
            }
            Op::Image(req) => {
                req.validate().map_err(bad)?;
                let image = match self {
                    Backend::Fixture(b) => b.image(req).await,
                    Backend::Native(b) => b.image(req).await,
                }
                .map_err(failed)?;
                if image.data.len() > IMAGE_BASE64_MAX {
                    return Err(CallError::new(
                        ErrorCode::BadRequest,
                        format!("image is too large to send ({} bytes)", image.data.len()),
                    ));
                }
                Ok(Reply::Image(image))
            }
            Op::Sources(req) => {
                req.validate().map_err(bad)?;
                let mut sources = match self {
                    Backend::Fixture(b) => b.sources(req).await,
                    Backend::Native(b) => b.sources(req).await,
                }
                .map_err(failed)?;
                sources.retain(|s| s.sessions > 0);
                sources.sort_by(|a, b| a.source.cmp(&b.source));
                Ok(Reply::Sources { sources })
            }
            Op::Ping | Op::Info | Op::BrokerStatus => Err(CallError::new(
                ErrorCode::Internal,
                format!("{} is not a backend operation", op.name()),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ReadRequest, RecordView, SessionSummary};

    #[tokio::test]
    async fn record_chars_cut_each_record_before_the_page_budget() {
        let record = |i: u32| RecordView {
            record_id: format!("r{i}"),
            ts_ms: i as i64,
            role: if i == 1 { "tool_result" } else { "assistant" }.into(),
            tool_name: None,
            text: "字".repeat(400),
            total_chars: 400,
            truncated: false,
            images: Vec::new(),
        };
        let session = SessionSummary {
            source: "claude".into(),
            session_id: "s".into(),
            source_path: "/s".into(),
            project: String::new(),
            cwd: None,
            title: None,
            started_ms: None,
            last_ms: 1,
            message_count: Some(6),
            kind: None,
            resume_cmd: None,
        };
        let data = fixture::FixtureData {
            sessions: vec![session],
            records: [("s".to_string(), (0..6).map(record).collect())].into(),
            images: Default::default(),
        };
        let backend = Backend::Fixture(fixture::FixtureBackend::from_data(
            data,
            std::time::Duration::ZERO,
        ));
        let read = |record_chars| {
            Op::Read(ReadRequest {
                max_chars: 1000,
                tool_chars: Some(50),
                record_chars,
                ..ReadRequest::new("s")
            })
        };
        let Ok(Reply::Page(page)) = backend.execute(&read(None)).await else {
            panic!("a page");
        };
        assert_eq!(page.records.len(), 4, "the budget runs out in the fourth");
        assert_eq!(page.next_offset, Some(4));
        let Ok(Reply::Page(page)) = backend.execute(&read(Some(150))).await else {
            panic!("a page");
        };
        assert_eq!(page.records.len(), 6, "cut first, every record fits");
        assert_eq!(page.next_offset, None);
        let lengths: Vec<usize> = page
            .records
            .iter()
            .map(|r| r.text.chars().count())
            .collect();
        assert_eq!(lengths, [150, 50, 150, 150, 150, 150]);
        assert!(page.records.iter().all(|r| r.truncated));
    }

    #[test]
    fn an_old_memex_config_says_what_to_change() {
        let config = BackendConfig {
            kind: BackendKind::Memex,
            ..BackendConfig::default()
        };
        let Err(err) = Backend::from_config(&config) else {
            panic!("the memex backend is gone");
        };
        assert!(err.to_string().contains("kind = \"native\""), "{err}");
    }
}
