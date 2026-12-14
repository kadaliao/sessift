//! Requests to the machines, off the UI thread. This machine is queried in-process; each other
//! machine through one SSH connection that lives as long as the app (reconnected when it
//! drops). Results come back as [`Event`]s, and each one wakes the UI.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use base64::Engine;
use sessift::backend::Backend;
use sessift::client::{ConnectOptions, Connection};
use sessift::config::{Config, LOCAL, Paths};
use sessift::model::{
    Filters, ImageRequest, MAX_CHARS_MAX, Page, ReadRequest, RecordView, SearchHit, SearchRequest,
    SessionSummary, SessionsRequest,
};
use sessift::proto::{CallError, ErrorCode, Op, Reply};
use tokio::sync::{OnceCell, Semaphore};
use tokio::task::JoinHandle;

/// A session on a machine.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionKey {
    pub machine: String,
    pub session_id: String,
    pub source_path: String,
}

/// One image of one record.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImageKey {
    pub machine: String,
    pub session_id: String,
    pub record_id: String,
    pub index: u32,
}

pub enum Event {
    Sessions {
        generation: u64,
        machine: String,
        result: Result<Vec<SessionSummary>, String>,
    },
    Hits {
        generation: u64,
        machine: String,
        result: Result<Vec<SearchHit>, String>,
    },
    /// The session's summary (title, directory, resume command), looked up when it opens.
    Summary {
        load: u64,
        summary: Option<SessionSummary>,
    },
    /// The next records of the open session, in order.
    Page {
        load: u64,
        result: Result<Page, String>,
    },
    /// One record again, whole (its tool output had been cut short).
    Full {
        load: u64,
        index: usize,
        result: Result<RecordView, String>,
    },
    Image {
        key: ImageKey,
        result: Result<(String, Vec<u8>), String>,
    },
}

/// Records per page when reading a session.
const PAGE: u32 = 200;
/// What a page keeps of each tool call and output from another machine; the rest is fetched
/// when the call is opened. This machine sends them whole.
const REMOTE_TOOL_CHARS: u32 = 2000;
/// Reading pages and images may move megabytes over a slow link.
const SLOW_TIMEOUT: Duration = Duration::from_secs(90);

pub struct Service {
    runtime: tokio::runtime::Runtime,
    inner: Arc<Inner>,
    pub events: mpsc::Receiver<Event>,
    machines: Vec<String>,
}

/// One machine's connection, made on first use and again after it drops.
type Slot = Arc<tokio::sync::Mutex<Option<Arc<Connection>>>>;

struct Inner {
    paths: Paths,
    config: Config,
    local: OnceCell<Result<Arc<Backend>, String>>,
    remotes: Mutex<HashMap<String, Slot>>,
    images: Semaphore,
    tx: mpsc::Sender<Event>,
    ctx: eframe::egui::Context,
}

impl Service {
    pub fn start(ctx: eframe::egui::Context) -> anyhow::Result<Self> {
        let paths = Paths::from_env()?;
        let config = Config::load(&paths)?;
        let machines = config.select(&[])?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()?;
        let (tx, events) = mpsc::channel();
        let inner = Arc::new(Inner {
            paths,
            config,
            local: OnceCell::new(),
            remotes: Mutex::new(HashMap::new()),
            images: Semaphore::new(4),
            tx,
            ctx,
        });
        // Open the local index and connect to the others now, while the window comes up.
        for machine in &machines {
            let (inner, machine) = (inner.clone(), machine.clone());
            runtime.spawn(async move {
                let _ = inner
                    .call(&machine, Op::Ping, Duration::from_secs(30))
                    .await;
            });
        }
        Ok(Self {
            runtime,
            inner,
            events,
            machines,
        })
    }

    /// A service that asks no one, for tests of the views.
    #[cfg(test)]
    pub fn offline(ctx: eframe::egui::Context) -> Self {
        let (tx, events) = mpsc::channel();
        Self {
            runtime: tokio::runtime::Runtime::new().unwrap(),
            inner: Arc::new(Inner {
                paths: Paths {
                    home: "/nonexistent".into(),
                },
                config: Config::default(),
                local: OnceCell::new_with(Some(Err("offline".into()))),
                remotes: Mutex::new(HashMap::new()),
                images: Semaphore::new(1),
                tx,
                ctx,
            }),
            events,
            machines: Vec::new(),
        }
    }

    #[cfg(test)]
    pub fn idle_task(&self) -> JoinHandle<()> {
        self.runtime.spawn(async {})
    }

    /// Machines queried by default: this one and every enabled machine of the config.
    pub fn machines(&self) -> &[String] {
        &self.machines
    }

    pub fn config(&self) -> &Config {
        &self.inner.config
    }

    pub fn sessions(
        &self,
        generation: u64,
        machines: &[String],
        req: SessionsRequest,
    ) -> Vec<JoinHandle<()>> {
        machines
            .iter()
            .map(|machine| {
                let (inner, machine, req) = (self.inner.clone(), machine.clone(), req.clone());
                self.runtime.spawn(async move {
                    let timeout = inner.config.timeout().max(Duration::from_secs(20));
                    let result = match inner.call(&machine, Op::Sessions(req), timeout).await {
                        Ok(Reply::Sessions { sessions }) => Ok(sessions),
                        Ok(other) => Err(unexpected(&other)),
                        Err(err) => Err(describe(&machine, &err)),
                    };
                    inner.send(Event::Sessions {
                        generation,
                        machine,
                        result,
                    });
                })
            })
            .collect()
    }

    pub fn search(
        &self,
        generation: u64,
        machines: &[String],
        req: SearchRequest,
    ) -> Vec<JoinHandle<()>> {
        machines
            .iter()
            .map(|machine| {
                let (inner, machine, req) = (self.inner.clone(), machine.clone(), req.clone());
                self.runtime.spawn(async move {
                    let timeout = inner.config.timeout().max(Duration::from_secs(20));
                    let result = match inner.call(&machine, Op::Search(req), timeout).await {
                        Ok(Reply::Search { hits }) => Ok(hits),
                        Ok(other) => Err(unexpected(&other)),
                        Err(err) => Err(describe(&machine, &err)),
                    };
                    inner.send(Event::Hits {
                        generation,
                        machine,
                        result,
                    });
                })
            })
            .collect()
    }

    /// Look up the session's summary and read it page after page from the start.
    pub fn open(&self, load: u64, key: SessionKey) -> JoinHandle<()> {
        let inner = self.inner.clone();
        self.runtime.spawn(async move {
            let lookup = {
                let (inner, key) = (inner.clone(), key.clone());
                tokio::spawn(async move {
                    let summary = inner.summary(&key).await;
                    inner.send(Event::Summary { load, summary });
                })
            };
            let mut offset = 0;
            loop {
                let req = ReadRequest {
                    source_path: (!key.source_path.is_empty()).then(|| key.source_path.clone()),
                    offset,
                    limit: PAGE,
                    max_chars: MAX_CHARS_MAX,
                    tool_chars: (key.machine != LOCAL).then_some(REMOTE_TOOL_CHARS),
                    ..ReadRequest::new(&key.session_id)
                };
                let result = match inner.call(&key.machine, Op::Read(req), SLOW_TIMEOUT).await {
                    Ok(Reply::Page(page)) => Ok(page),
                    Ok(other) => Err(unexpected(&other)),
                    Err(err) => Err(describe(&key.machine, &err)),
                };
                let next = match &result {
                    // A page that brings nothing would loop forever.
                    Ok(page) if !page.records.is_empty() => page.next_offset,
                    _ => None,
                };
                inner.send(Event::Page { load, result });
                match next {
                    Some(next) if next > offset => offset = next,
                    _ => break,
                }
            }
            let _ = lookup.await;
        })
    }

    /// Read record `index` of the session again, without cutting its tool text.
    pub fn full(&self, load: u64, key: &SessionKey, index: usize) {
        let (inner, key) = (self.inner.clone(), key.clone());
        self.runtime.spawn(async move {
            let req = ReadRequest {
                source_path: (!key.source_path.is_empty()).then(|| key.source_path.clone()),
                offset: index as u32,
                limit: 1,
                max_chars: MAX_CHARS_MAX,
                ..ReadRequest::new(&key.session_id)
            };
            let result = match inner.call(&key.machine, Op::Read(req), SLOW_TIMEOUT).await {
                Ok(Reply::Page(mut page)) if !page.records.is_empty() => {
                    Ok(page.records.swap_remove(0))
                }
                Ok(Reply::Page(_)) => Err("这条记录已经不在了".into()),
                Ok(other) => Err(unexpected(&other)),
                Err(err) => Err(describe(&key.machine, &err)),
            };
            inner.send(Event::Full {
                load,
                index,
                result,
            });
        });
    }

    pub fn image(&self, key: ImageKey) {
        let inner = self.inner.clone();
        self.runtime.spawn(async move {
            let _permit = inner.images.acquire().await;
            let req = ImageRequest {
                record_id: key.record_id.clone(),
                session_id: Some(key.session_id.clone()),
                index: key.index,
            };
            let result = match inner.call(&key.machine, Op::Image(req), SLOW_TIMEOUT).await {
                Ok(Reply::Image(image)) => base64::engine::general_purpose::STANDARD
                    .decode(image.data.trim())
                    .map(|bytes| (image.media_type, bytes))
                    .map_err(|err| format!("图片数据不是 base64：{err}")),
                Ok(other) => Err(unexpected(&other)),
                Err(err) if err.code == ErrorCode::Unsupported => Err(format!(
                    "{} 上的 sessift 太旧，不能取图片：运行 sessift remote install {}",
                    key.machine, key.machine
                )),
                Err(err) => Err(describe(&key.machine, &err)),
            };
            inner.send(Event::Image { key, result });
        });
    }
}

impl Inner {
    fn send(&self, event: Event) {
        let _ = self.tx.send(event);
        self.ctx.request_repaint();
    }

    async fn local(&self) -> Result<Arc<Backend>, CallError> {
        self.local
            .get_or_init(|| async {
                Backend::from_config(&self.config.backend)
                    .map(Arc::new)
                    .map_err(|err| format!("{err:#}"))
            })
            .await
            .clone()
            .map_err(|message| CallError::new(ErrorCode::Backend, message))
    }

    /// The machine's connection, connecting when there is none or it has closed.
    async fn connection(&self, machine: &str) -> Result<Arc<Connection>, CallError> {
        let slot = self
            .remotes
            .lock()
            .unwrap()
            .entry(machine.to_string())
            .or_default()
            .clone();
        // One connection attempt at a time per machine.
        let mut slot = slot.lock().await;
        if let Some(conn) = slot.as_ref().filter(|c| !c.is_closed()) {
            return Ok(conn.clone());
        }
        let spec = self
            .config
            .spec(machine)
            .map_err(|err| CallError::new(ErrorCode::BadRequest, err.to_string()))?;
        let opts = ConnectOptions {
            timeout: self.config.connect_timeout(),
            control_master: true,
        };
        let conn = Arc::new(Connection::connect(&spec, &self.paths, &opts).await?);
        *slot = Some(conn.clone());
        Ok(conn)
    }

    async fn call(&self, machine: &str, op: Op, timeout: Duration) -> Result<Reply, CallError> {
        if machine == LOCAL {
            return match op {
                Op::Ping => self
                    .local()
                    .await
                    .map(|_| Reply::Pong { server_time_ms: 0 }),
                op => self.local().await?.execute(&op).await,
            };
        }
        let mut retried = false;
        loop {
            let conn = tokio::time::timeout(timeout, self.connection(machine))
                .await
                .map_err(|_| CallError::new(ErrorCode::Timeout, "连接超时"))??;
            match conn.call(op.clone(), timeout).await {
                Ok(response) => return Ok(response.reply),
                // The connection died under us (sleep, network change): one fresh try. All
                // operations are read-only, so repeating one is safe.
                Err(err) if err.code == ErrorCode::Disconnected && !retried => retried = true,
                Err(err) => return Err(err),
            }
        }
    }

    async fn summary(&self, key: &SessionKey) -> Option<SessionSummary> {
        let req = SessionsRequest {
            limit: 20,
            filters: Filters {
                session_id: Some(key.session_id.clone()),
                kind: Some("all".into()),
                ..Filters::default()
            },
            ..SessionsRequest::default()
        };
        let timeout = self.config.timeout().max(Duration::from_secs(20));
        match self.call(&key.machine, Op::Sessions(req), timeout).await {
            Ok(Reply::Sessions { sessions }) => sessions
                .iter()
                .find(|s| s.source_path == key.source_path)
                .or(sessions.first())
                .cloned(),
            _ => None,
        }
    }
}

fn unexpected(reply: &Reply) -> String {
    format!("意外的回复：{reply:?}").chars().take(200).collect()
}

fn describe(machine: &str, err: &CallError) -> String {
    format!("{machine}：{}", err.message)
}
