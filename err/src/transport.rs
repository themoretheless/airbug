//! Asynchronous bounded HTTP transport to airbug-hub `/api/v1/errors` and `/api/v1/sessions`.
use crate::event::{Event, SessionUpdate};
use std::{
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

const MAX_TRANSPORT_QUEUE: usize = 256;

/// Failure while delivering an event.
#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("HTTP request failed: {0}")]
    Http(String),
    #[error("hub rejected event: HTTP {status} ({body})")]
    Rejected { status: u16, body: String },
}

/// Pluggable delivery for [`Event`] and [`SessionUpdate`] (DIP / test doubles).
pub trait EventTransport: Send + Sync {
    fn send(&self, event: &Event) -> Result<(), TransportError>;

    fn send_session(&self, _session: &SessionUpdate) -> Result<(), TransportError> {
        Ok(())
    }

    /// Wait up to `timeout` for queued background events to be delivered.
    fn flush(&self, _timeout: Duration) -> Result<(), TransportError> {
        Ok(())
    }
}

enum WorkerRequest {
    Send {
        url: String,
        body: serde_json::Value,
    },
    Flush {
        reply: mpsc::SyncSender<()>,
    },
}

struct WorkerHandle {
    tx: mpsc::SyncSender<WorkerRequest>,
}

impl std::fmt::Debug for WorkerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkerHandle").finish()
    }
}

/// Enqueues events onto a bounded background OS worker thread over HTTP.
///
/// `send` and `send_session` never block the caller thread (safe inside Tokio
/// `Future::poll`, Tower middleware, tracing layers, and panic hooks). Use
/// [`EventTransport::flush`] or [`crate::Guard::flush`] to wait for delivery on
/// shutdown.
#[derive(Debug, Clone)]
pub struct HttpTransport {
    pub endpoint: String,
    pub hub_id: Option<String>,
    worker: Arc<WorkerHandle>,
}

impl HttpTransport {
    pub fn new(endpoint: impl Into<String>) -> Result<Self, TransportError> {
        Self::with_hub_id(endpoint, None)
    }

    pub fn with_hub_id(
        endpoint: impl Into<String>,
        hub_id: Option<String>,
    ) -> Result<Self, TransportError> {
        let endpoint = endpoint.into();
        let hub_id = hub_id.filter(|s| !s.trim().is_empty());
        let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), TransportError>>(1);
        let (req_tx, req_rx) = mpsc::sync_channel::<WorkerRequest>(MAX_TRANSPORT_QUEUE);

        std::thread::Builder::new()
            .name("airbug-err-http".into())
            .spawn(move || {
                let client = match reqwest::blocking::Client::builder()
                    .connect_timeout(Duration::from_millis(500))
                    .timeout(Duration::from_secs(5))
                    .build()
                {
                    Ok(c) => {
                        let _ = init_tx.send(Ok(()));
                        c
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(TransportError::Http(e.to_string())));
                        return;
                    }
                };

                while let Ok(msg) = req_rx.recv() {
                    match msg {
                        WorkerRequest::Send { url, body } => {
                            let res = match client.post(&url).json(&body).send() {
                                Ok(response) => {
                                    let status = response.status();
                                    if status.is_success() {
                                        Ok(())
                                    } else {
                                        let body = response.text().unwrap_or_default();
                                        Err(TransportError::Rejected {
                                            status: status.as_u16(),
                                            body,
                                        })
                                    }
                                }
                                Err(e) => Err(TransportError::Http(e.to_string())),
                            };
                            if let Err(err) = res {
                                crate::record_transport_failure(&err);
                            }
                        }
                        WorkerRequest::Flush { reply } => {
                            let _ = reply.send(());
                        }
                    }
                }
            })
            .map_err(|e| TransportError::Http(e.to_string()))?;

        init_rx
            .recv()
            .map_err(|e| TransportError::Http(e.to_string()))??;

        Ok(Self {
            endpoint,
            hub_id,
            worker: Arc::new(WorkerHandle { tx: req_tx }),
        })
    }

    pub(crate) fn resolved_url(&self) -> String {
        let base = self.endpoint.trim_end_matches('/');
        if let Some(ref hub_id) = self.hub_id {
            let hub_id = hub_id.trim_matches('/');
            if !hub_id.is_empty() && !base.ends_with(&format!("/{hub_id}")) {
                return format!("{base}/{hub_id}");
            }
        }
        self.endpoint.clone()
    }

    pub(crate) fn resolved_sessions_url(&self) -> String {
        let mut base = self.endpoint.trim_end_matches('/');
        let hub_id = self
            .hub_id
            .as_deref()
            .map(|id| id.trim_matches('/'))
            .filter(|id| !id.is_empty());
        if let Some(id) = hub_id
            && let Some(stripped) = base.strip_suffix(&format!("/{id}"))
        {
            base = stripped.trim_end_matches('/');
        }
        let sessions_base = if let Some((prefix, _)) = base.split_once("/api/v1/errors") {
            format!("{prefix}/api/v1/sessions")
        } else {
            format!("{base}/sessions")
        };
        match hub_id {
            Some(id) => format!("{sessions_base}/{id}"),
            None => sessions_base,
        }
    }

    fn enqueue_json(&self, url: String, body: serde_json::Value) -> Result<(), TransportError> {
        let tx = &self.worker.tx;
        tx.try_send(WorkerRequest::Send { url, body })
            .map_err(|e| match e {
                mpsc::TrySendError::Full(_) => {
                    TransportError::Http("transport queue full; event dropped".into())
                }
                mpsc::TrySendError::Disconnected(_) => {
                    TransportError::Http("transport worker disconnected".into())
                }
            })
    }
}

impl EventTransport for HttpTransport {
    fn send(&self, event: &Event) -> Result<(), TransportError> {
        let body = serde_json::to_value(event).map_err(|e| TransportError::Http(e.to_string()))?;
        self.enqueue_json(self.resolved_url(), body)
    }

    fn send_session(&self, session: &SessionUpdate) -> Result<(), TransportError> {
        let body =
            serde_json::to_value(session).map_err(|e| TransportError::Http(e.to_string()))?;
        self.enqueue_json(self.resolved_sessions_url(), body)
    }

    fn flush(&self, timeout: Duration) -> Result<(), TransportError> {
        let started = Instant::now();
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let tx = &self.worker.tx;
        let mut request = WorkerRequest::Flush { reply: reply_tx };
        loop {
            match tx.try_send(request) {
                Ok(()) => break,
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    return Err(TransportError::Http("transport worker disconnected".into()));
                }
                Err(mpsc::TrySendError::Full(pending)) => {
                    request = pending;
                    let remaining = timeout.saturating_sub(started.elapsed());
                    if remaining.is_zero() {
                        return Err(TransportError::Http(format!(
                            "transport flush timed out after {timeout:?}"
                        )));
                    }
                    std::thread::sleep(remaining.min(Duration::from_millis(1)));
                }
            }
        }
        // Queue admission and acknowledgement share one budget.
        reply_rx
            .recv_timeout(timeout.saturating_sub(started.elapsed()))
            .map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => {
                    TransportError::Http(format!("transport flush timed out after {timeout:?}"))
                }
                mpsc::RecvTimeoutError::Disconnected => {
                    TransportError::Http("transport worker disconnected during flush".into())
                }
            })
    }
}

/// Deprecated alias for [`HttpTransport`].
#[deprecated(note = "renamed to HttpTransport")]
#[allow(dead_code)]
pub type Transport = HttpTransport;

/// In-memory [`EventTransport`] for tests and local inspection.
#[derive(Clone, Default)]
pub struct MemoryTransport {
    events: Arc<Mutex<Vec<Event>>>,
    sessions: Arc<Mutex<Vec<SessionUpdate>>>,
}

impl MemoryTransport {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn events(&self) -> Vec<Event> {
        self.events.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn sessions(&self) -> Vec<SessionUpdate> {
        self.sessions.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn last(&self) -> Option<Event> {
        self.events.lock().ok()?.last().cloned()
    }

    pub fn clear(&self) {
        if let Ok(mut g) = self.events.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.sessions.lock() {
            g.clear();
        }
    }

    pub fn len(&self) -> usize {
        self.events.lock().map(|g| g.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl EventTransport for MemoryTransport {
    fn send(&self, event: &Event) -> Result<(), TransportError> {
        if let Ok(mut g) = self.events.lock() {
            g.push(event.clone());
        }
        Ok(())
    }

    fn send_session(&self, session: &SessionUpdate) -> Result<(), TransportError> {
        if let Ok(mut g) = self.sessions.lock() {
            g.push(session.clone());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_queue_flush_obeys_deadline_without_a_running_receiver() {
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(WorkerRequest::Send {
            url: String::new(),
            body: serde_json::Value::Null,
        })
        .unwrap();
        let transport = HttpTransport {
            endpoint: String::new(),
            hub_id: None,
            worker: Arc::new(WorkerHandle { tx }),
        };
        let (done_tx, done_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            done_tx
                .send(transport.flush(Duration::from_millis(30)))
                .unwrap();
        });
        // A blocking enqueue cannot complete until rx is dropped. Always release
        // it before asserting so a regression cannot hang the test process.
        let result = done_rx.recv_timeout(Duration::from_secs(1));
        drop(rx);
        worker.join().unwrap();
        assert!(
            result
                .unwrap()
                .unwrap_err()
                .to_string()
                .contains("timed out")
        );
    }

    #[test]
    fn flush_waits_for_queued_work_and_reports_disconnect() {
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(WorkerRequest::Send {
            url: String::new(),
            body: serde_json::Value::Null,
        })
        .unwrap();
        let transport = HttpTransport {
            endpoint: String::new(),
            hub_id: None,
            worker: Arc::new(WorkerHandle { tx }),
        };
        let worker = std::thread::spawn(move || {
            assert!(matches!(rx.recv().unwrap(), WorkerRequest::Send { .. }));
            let WorkerRequest::Flush { reply } = rx.recv().unwrap() else {
                panic!("expected flush")
            };
            reply.send(()).unwrap();
        });
        transport.flush(Duration::from_secs(1)).unwrap();
        worker.join().unwrap();
        assert!(
            transport
                .flush(Duration::ZERO)
                .unwrap_err()
                .to_string()
                .contains("disconnected")
        );
    }

    #[test]
    fn queued_flush_acknowledgement_has_a_deadline() {
        let (tx, rx) = mpsc::sync_channel(1);
        let transport = HttpTransport {
            endpoint: String::new(),
            hub_id: None,
            worker: Arc::new(WorkerHandle { tx }),
        };
        assert!(
            transport
                .flush(Duration::ZERO)
                .unwrap_err()
                .to_string()
                .contains("timed out")
        );
        assert!(matches!(
            rx.try_recv().unwrap(),
            WorkerRequest::Flush { .. }
        ));
    }

    #[test]
    fn queue_admission_does_not_restart_the_flush_budget() {
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(WorkerRequest::Send {
            url: String::new(),
            body: serde_json::Value::Null,
        })
        .unwrap();
        let transport = HttpTransport {
            endpoint: String::new(),
            hub_id: None,
            worker: Arc::new(WorkerHandle { tx }),
        };
        let started = Instant::now();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(350));
            let _ = rx.recv();
            if let Ok(WorkerRequest::Flush { reply }) = rx.recv() {
                // Reply is within a restarted budget but outside the original one.
                std::thread::sleep(Duration::from_millis(350));
                let _ = reply.send(());
            }
        });
        let result = transport.flush(Duration::from_millis(500).saturating_sub(started.elapsed()));
        drop(transport);
        worker.join().unwrap();
        assert!(result.unwrap_err().to_string().contains("timed out"));
    }

    #[test]
    fn resolved_sessions_url_includes_hub_id_when_present() {
        let without_id = HttpTransport::new("http://127.0.0.1:8790/api/v1/errors").unwrap();
        assert_eq!(
            without_id.resolved_sessions_url(),
            "http://127.0.0.1:8790/api/v1/sessions"
        );

        let with_id = HttpTransport::with_hub_id(
            "http://127.0.0.1:8790/api/v1/errors",
            Some("/hub-uuid-42/".into()),
        )
        .unwrap();
        assert_eq!(
            with_id.resolved_sessions_url(),
            "http://127.0.0.1:8790/api/v1/sessions/hub-uuid-42"
        );

        let custom_with_embedded_id = HttpTransport::with_hub_id(
            "http://127.0.0.1:8790/custom/hub-uuid-42",
            Some("hub-uuid-42".into()),
        )
        .unwrap();
        assert_eq!(
            custom_with_embedded_id.resolved_sessions_url(),
            "http://127.0.0.1:8790/custom/sessions/hub-uuid-42"
        );
    }
}
