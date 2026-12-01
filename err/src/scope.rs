//! Thread-local scope + process-wide breadcrumb ring.
use crate::event::{Breadcrumb, Severity, User};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    sync::{Mutex, OnceLock},
};

const DEFAULT_MAX_BREADCRUMBS: usize = 100;

/// Mutable capture context (tags, user, extra, fingerprint override, trace context).
#[derive(Debug, Clone, Default)]
pub struct Scope {
    pub tags: BTreeMap<String, String>,
    pub user: Option<User>,
    pub extra: BTreeMap<String, serde_json::Value>,
    pub contexts: BTreeMap<String, serde_json::Value>,
    pub fingerprint: Option<Vec<String>>,
    pub level: Option<Severity>,
    pub trace_id: Option<String>,
    pub span_id: Option<String>,
}

impl Scope {
    pub fn set_tag(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.tags.insert(key.into(), value.into());
    }

    pub fn set_user(&mut self, user: User) {
        self.user = Some(user);
    }

    pub fn set_extra(&mut self, key: impl Into<String>, value: serde_json::Value) {
        self.extra.insert(key.into(), value);
    }

    pub fn set_context(&mut self, key: impl Into<String>, value: serde_json::Value) {
        self.contexts.insert(key.into(), value);
    }

    pub fn set_fingerprint(&mut self, parts: impl IntoIterator<Item = impl Into<String>>) {
        self.fingerprint = Some(parts.into_iter().map(Into::into).collect());
    }

    pub fn set_level(&mut self, level: Severity) {
        self.level = Some(level);
    }

    pub fn set_trace_context(&mut self, trace_id: impl Into<String>, span_id: Option<String>) {
        let tid = trace_id.into();
        self.trace_id = (!tid.trim().is_empty()).then_some(tid);
        self.span_id = span_id.filter(|sid| !sid.trim().is_empty());
    }

    pub fn clear_trace_context(&mut self) {
        self.trace_id = None;
        self.span_id = None;
    }

    pub fn clear(&mut self) {
        *self = Scope::default();
    }
}

thread_local! {
    static SCOPE: RefCell<Scope> = RefCell::new(Scope::default());
}

static BREADCRUMBS: OnceLock<Mutex<BreadcrumbRing>> = OnceLock::new();

#[derive(Debug)]
struct BreadcrumbRing {
    max: usize,
    items: VecDeque<Breadcrumb>,
}

impl BreadcrumbRing {
    fn new(max: usize) -> Self {
        Self {
            max: max.max(1),
            items: VecDeque::new(),
        }
    }

    fn push(&mut self, crumb: Breadcrumb) {
        if self.items.len() >= self.max {
            self.items.pop_front();
        }
        self.items.push_back(crumb);
    }

    fn snapshot(&self) -> Vec<Breadcrumb> {
        self.items.iter().cloned().collect()
    }
}

fn ring() -> &'static Mutex<BreadcrumbRing> {
    BREADCRUMBS.get_or_init(|| Mutex::new(BreadcrumbRing::new(DEFAULT_MAX_BREADCRUMBS)))
}

pub(crate) fn configure_max_breadcrumbs(max: usize) {
    if let Ok(mut g) = ring().lock() {
        g.max = max.max(1);
        while g.items.len() > g.max {
            g.items.pop_front();
        }
    }
}

/// Record a breadcrumb in the process-wide ring buffer (up to `max_breadcrumbs` most recent entries are attached to captured events).
pub fn add_breadcrumb(category: impl Into<String>, message: impl Into<String>, level: Severity) {
    add_breadcrumb_with_data(category, None::<String>, message, level, BTreeMap::new());
}

/// Record a breadcrumb with an optional Sentry-style `type` (`"http"`, `"navigation"`, `"query"`, `"default"`)
/// and structured key-value `data`.
pub fn add_breadcrumb_with_data(
    category: impl Into<String>,
    ty: Option<impl Into<String>>,
    message: impl Into<String>,
    level: Severity,
    data: BTreeMap<String, serde_json::Value>,
) {
    let crumb = Breadcrumb {
        timestamp: crate::iso_now(),
        ty: ty.map(Into::into).filter(|s| !s.trim().is_empty()),
        category: category.into(),
        message: message.into(),
        level,
        data,
    };
    if let Ok(mut g) = ring().lock() {
        g.push(crumb);
    }
}

/// Snapshot the current breadcrumb ring buffer for an outgoing event.
pub(crate) fn take_breadcrumbs() -> Vec<Breadcrumb> {
    ring().lock().map(|g| g.snapshot()).unwrap_or_default()
}

/// Mutate the current thread's scope.
pub fn configure_scope<F, R>(f: F) -> R
where
    F: FnOnce(&mut Scope) -> R,
{
    SCOPE.with(|cell| f(&mut cell.borrow_mut()))
}

pub(crate) fn with_scope<F>(f: F)
where
    F: FnOnce(&Scope),
{
    let _ = SCOPE.try_with(|cell| {
        if let Ok(guard) = cell.try_borrow() {
            f(&guard);
        }
    });
}

/// RAII guard that restores the previous thread-local [`Scope`] when dropped.
pub struct ScopeGuard {
    previous: Option<Scope>,
}

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        if let Some(prev) = self.previous.take() {
            let _ = SCOPE.try_with(|cell| {
                if let Ok(mut b) = cell.try_borrow_mut() {
                    *b = prev;
                }
            });
        }
    }
}

/// Push a fresh cloned child scope for the current thread and restore the previous
/// scope when the returned [`ScopeGuard`] is dropped (including across unwinds).
pub fn push_scope() -> ScopeGuard {
    let previous = SCOPE
        .try_with(|cell| cell.try_borrow().ok().map(|b| b.clone()))
        .ok()
        .flatten();
    ScopeGuard { previous }
}

/// Temporarily swap in `temp`, returning a [`ScopeGuard`] that restores the prior
/// scope when dropped.
pub(crate) fn swap_scope(temp: Scope) -> ScopeGuard {
    let previous = SCOPE
        .try_with(|cell| {
            cell.try_borrow_mut()
                .ok()
                .map(|mut b| std::mem::replace(&mut *b, temp))
        })
        .ok()
        .flatten();
    ScopeGuard { previous }
}

pub(crate) fn snapshot_scope() -> Scope {
    SCOPE
        .try_with(|cell| cell.try_borrow().ok().map(|b| b.clone()))
        .ok()
        .flatten()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breadcrumb_ring_overflow_drops_oldest() {
        let mut ring = BreadcrumbRing::new(3);
        for msg in ["1", "2", "3", "4"] {
            ring.push(Breadcrumb {
                timestamp: "t".into(),
                ty: None,
                category: "a".into(),
                message: msg.into(),
                level: Severity::Info,
                data: BTreeMap::new(),
            });
        }
        let crumbs = ring.snapshot();
        assert_eq!(crumbs.len(), 3);
        assert_eq!(crumbs[0].message, "2");
        assert_eq!(crumbs[2].message, "4");
    }
}
