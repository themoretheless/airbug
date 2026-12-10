//! Dashboard mode for applications that use airbug.
//!
//! `airbug-dashboard` is the application-side facade for a local
//! [`airbug-hub`](https://github.com/themoretheless/airbug): one call installs
//! OpenTelemetry traces, metrics, and logs (OTLP/HTTP) plus panic and error
//! reporting (`airbug-err`), all pointed at the hub started by
//! `cargo airbug serve` or `cargo airbug up`.
//!
//! ```no_run
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let dashboard = airbug_dashboard::init("checkout-api")?;
//! airbug_otel::log_info("checkout", "service started");
//! dashboard.shutdown()?;
//! # Ok(())
//! # }
//! ```
//!
//! # Launch mode
//!
//! The mode is opt-in at launch time. An application always calls [`init`],
//! but nothing is installed unless `AIRBUG_DASHBOARD=1` is present:
//!
//! ```sh
//! AIRBUG_DASHBOARD=1 cargo run -p my-app
//! # or start the whole stack declared in .airbug/stack.json:
//! cargo airbug up
//! ```
//!
//! `cargo airbug up` injects `AIRBUG_DASHBOARD=1` and the hub/OTLP addresses
//! into every resource it starts, so those applications need no extra flags.
//! With `AIRBUG_DASHBOARD=0`, or when the variable is unset, [`init`] returns
//! a disabled [`DashboardGuard`] and installs nothing — production launches
//! are unaffected.
//!
//! # What lands where
//!
//! | Signal | Dashboard tab | Notes |
//! |--------|---------------|-------|
//! | Traces, metrics, logs | `/#/traces`, `/#/metrics`, `/#/logs` | OTLP/HTTP to the hub collector (`:4318` by default) |
//! | Panics and errors | `/#/issues` | `POST /api/v1/errors` with `airbug.hub_id` routing |
//! | `tracing` events | `/#/logs` | `airbug_otel::tracing_layer()` is installed when possible |
//! | Profiles | `/#/profiles` | Export batches with [`airbug_otel::export_profiles_http`] to [`DashboardGuard::profiles_endpoint`] |
//!
//! Test and benchmark runs are recorded by `cargo airbug test` and
//! `cargo airbug bench` directly in the same run store; dashboard mode only
//! covers the running application process.

use std::{fmt, time::Duration};

use airbug_err::{Options as ErrorOptions, TransportError};
use airbug_otel::{TelemetryConfig, TelemetryError, TraceSampler};

pub use airbug_err;
pub use airbug_otel;

/// Environment variable that turns dashboard mode on (`1`) or off (`0`).
pub const MODE_ENV: &str = "AIRBUG_DASHBOARD";

/// Local hub address used by `cargo airbug serve` and `cargo airbug up`.
pub const DEFAULT_HUB_URL: &str = "http://127.0.0.1:8790";

/// OTLP/HTTP collector address started by the hub with `--collector`.
pub const DEFAULT_OTLP_ENDPOINT: &str = "http://127.0.0.1:4318";

/// Service name used when neither the builder nor `OTEL_SERVICE_NAME` sets one.
pub const DEFAULT_SERVICE_NAME: &str = "airbug-app";

/// Builder for dashboard mode.
///
/// Every field is optional: unset values fall back to the standard
/// environment variables and then to the local defaults. Explicit builder
/// values win over the environment.
#[derive(Debug, Clone)]
pub struct Dashboard {
    service: Option<String>,
    environment: Option<String>,
    release: Option<String>,
    hub: Option<String>,
    otlp_endpoint: Option<String>,
    errors_endpoint: Option<String>,
    enabled: Option<bool>,
    tracing: bool,
}

impl Default for Dashboard {
    fn default() -> Self {
        Self {
            service: None,
            environment: None,
            release: None,
            hub: None,
            otlp_endpoint: None,
            errors_endpoint: None,
            enabled: None,
            tracing: true,
        }
    }
}

impl Dashboard {
    /// A builder with local defaults and `tracing` bridging enabled.
    pub fn new() -> Self {
        Self::default()
    }

    /// `service.name` resource attribute and the error event service.
    ///
    /// Falls back to `OTEL_SERVICE_NAME`, then [`DEFAULT_SERVICE_NAME`].
    pub fn service(mut self, service: impl Into<String>) -> Self {
        self.service = Some(service.into());
        self
    }

    /// `deployment.environment.name` resource attribute.
    ///
    /// Falls back to `AIRBUG_ENVIRONMENT`.
    pub fn environment(mut self, environment: impl Into<String>) -> Self {
        self.environment = Some(environment.into());
        self
    }

    /// Release version: `service.version` on telemetry and the release-health
    /// session key on error events.
    ///
    /// Falls back to `AIRBUG_RELEASE`.
    pub fn release(mut self, release: impl Into<String>) -> Self {
        self.release = Some(release.into());
        self
    }

    /// Hub base URL, for example `http://127.0.0.1:8790`.
    ///
    /// Falls back to `AIRBUG_HUB`, then [`DEFAULT_HUB_URL`]. Must be an
    /// `http://` URL: the hub is a local-only developer tool.
    pub fn hub(mut self, hub: impl Into<String>) -> Self {
        self.hub = Some(hub.into());
        self
    }

    /// OTLP/HTTP endpoint for traces, metrics, and logs.
    ///
    /// Falls back to `OTEL_EXPORTER_OTLP_ENDPOINT`, then
    /// [`DEFAULT_OTLP_ENDPOINT`].
    pub fn otlp_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.otlp_endpoint = Some(endpoint.into());
        self
    }

    /// Error ingest endpoint.
    ///
    /// Falls back to `AIRBUG_ERR_ENDPOINT`, then `{hub}/api/v1/errors`.
    pub fn errors_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.errors_endpoint = Some(endpoint.into());
        self
    }

    /// Force the mode on (`true`) or off (`false`), overriding
    /// `AIRBUG_DASHBOARD`.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = Some(enabled);
        self
    }

    /// Install a `tracing` subscriber with the OTel bridge when the process
    /// does not have a global subscriber yet. Default: `true`.
    ///
    /// Set this to `false` when the application composes its own subscriber;
    /// add `airbug_otel::tracing_layer()` to it instead.
    pub fn tracing(mut self, tracing: bool) -> Self {
        self.tracing = tracing;
        self
    }

    /// Whether dashboard mode is on for this builder in the current process.
    pub fn is_enabled(&self) -> bool {
        self.enabled
            .unwrap_or_else(|| enabled_from_env(&|key| std::env::var(key).ok()))
    }

    /// Install telemetry and error reporting, and return the guard.
    ///
    /// When the mode is off this returns a disabled guard without touching
    /// global providers, subscribers, or the network.
    pub fn init(self) -> Result<DashboardGuard, DashboardError> {
        let resolved = self.resolve_with(&|key| std::env::var(key).ok())?;
        if !resolved.enabled {
            return Ok(DashboardGuard::disabled(resolved));
        }

        let mut telemetry = TelemetryConfig::new()
            .service_name(resolved.service.clone())
            .endpoint(resolved.otlp_endpoint.clone())
            // Dashboard mode is HTTP/OTLP by contract: the hub's built-in
            // collector speaks HTTP on :4318, so an inherited
            // OTEL_EXPORTER_OTLP_PROTOCOL must not redirect the app to gRPC.
            .protocol(airbug_otel::Protocol::Http)
            .sampler(TraceSampler::ParentBasedRatio(1.0));
        if let Some(environment) = &resolved.environment {
            telemetry = telemetry.environment(environment.clone());
        }
        if let Some(release) = &resolved.release {
            telemetry = telemetry.service_version(release.clone());
        }
        if let Some(hub_id) = &resolved.hub_id {
            telemetry = telemetry.hub_id(hub_id.clone());
        }
        let telemetry = airbug_otel::init(telemetry)?;

        let mut errors = ErrorOptions::new()
            .service(resolved.service.clone())
            .endpoint(resolved.errors_endpoint.clone());
        if let Some(environment) = &resolved.environment {
            errors = errors.environment(environment.clone());
        }
        if let Some(release) = &resolved.release {
            errors = errors.release(release.clone());
        }
        if let Some(hub_id) = &resolved.hub_id {
            errors = errors.hub_id(hub_id.clone());
        }
        let errors = airbug_err::init(errors)?;

        let tracing_installed = self.tracing && install_tracing();

        Ok(DashboardGuard {
            errors: Some(errors),
            telemetry: Some(telemetry),
            tracing_installed,
            resolved,
        })
    }

    fn resolve_with(
        &self,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Resolved, DashboardError> {
        let service = self
            .service
            .clone()
            .or_else(|| clean(env("OTEL_SERVICE_NAME")))
            .unwrap_or_else(|| DEFAULT_SERVICE_NAME.to_string());
        let enabled = self.enabled.unwrap_or_else(|| enabled_from_env(env));

        if !enabled {
            return Ok(Resolved {
                enabled: false,
                service,
                environment: None,
                release: None,
                hub_id: None,
                hub: DEFAULT_HUB_URL.to_string(),
                otlp_endpoint: DEFAULT_OTLP_ENDPOINT.to_string(),
                profiles_endpoint: DEFAULT_OTLP_ENDPOINT.to_string(),
                errors_endpoint: format!("{DEFAULT_HUB_URL}/api/v1/errors"),
            });
        }

        let hub = normalize_hub(
            self.hub
                .clone()
                .or_else(|| clean(env("AIRBUG_HUB")))
                .unwrap_or_else(|| DEFAULT_HUB_URL.to_string()),
        )?;
        let otlp_endpoint = normalize_endpoint(
            self.otlp_endpoint
                .clone()
                .or_else(|| clean(env("OTEL_EXPORTER_OTLP_ENDPOINT")))
                .unwrap_or_else(|| DEFAULT_OTLP_ENDPOINT.to_string()),
            "OTLP endpoint",
        )?;
        let profiles_endpoint = normalize_endpoint(
            clean(env("AIRBUG_PROFILES_HTTP_ENDPOINT")).unwrap_or_else(|| otlp_endpoint.clone()),
            "profiles endpoint",
        )?;
        let errors_endpoint = normalize_endpoint(
            self.errors_endpoint
                .clone()
                .or_else(|| clean(env("AIRBUG_ERR_ENDPOINT")))
                .unwrap_or_else(|| format!("{hub}/api/v1/errors")),
            "error ingest endpoint",
        )?;

        Ok(Resolved {
            enabled: true,
            service,
            environment: self
                .environment
                .clone()
                .or_else(|| clean(env("AIRBUG_ENVIRONMENT"))),
            release: self
                .release
                .clone()
                .or_else(|| clean(env("AIRBUG_RELEASE"))),
            hub_id: clean(env("AIRBUG_HUB_ID")),
            hub,
            otlp_endpoint,
            profiles_endpoint,
            errors_endpoint,
        })
    }
}

/// Enable dashboard mode for `service`, using the environment for everything
/// else.
///
/// Equivalent to [`Dashboard::new`] with [`Dashboard::service`].
pub fn init(service: impl Into<String>) -> Result<DashboardGuard, DashboardError> {
    Dashboard::new().service(service).init()
}

/// Whether `AIRBUG_DASHBOARD` currently enables dashboard mode.
pub fn enabled() -> bool {
    enabled_from_env(&|key| std::env::var(key).ok())
}

/// Guard returned by [`Dashboard::init`].
///
/// Dropping the guard flushes error events and shuts the telemetry providers
/// down. Call [`DashboardGuard::shutdown`] when the exact exit point matters.
pub struct DashboardGuard {
    // Declared before `telemetry` so error events flush while spans are still
    // being recorded.
    errors: Option<airbug_err::Guard>,
    telemetry: Option<airbug_otel::TelemetryGuard>,
    tracing_installed: bool,
    resolved: Resolved,
}

impl DashboardGuard {
    /// A guard that owns nothing; used when the mode is off.
    fn disabled(resolved: Resolved) -> Self {
        Self {
            errors: None,
            telemetry: None,
            tracing_installed: false,
            resolved,
        }
    }

    /// Whether this guard actually installed providers.
    pub fn is_enabled(&self) -> bool {
        self.resolved.enabled
    }

    /// Whether [`Dashboard::init`] installed a `tracing` subscriber.
    ///
    /// `false` also means the application already had a global subscriber and
    /// must add `airbug_otel::tracing_layer()` to it to bridge events.
    pub fn tracing_installed(&self) -> bool {
        self.tracing_installed
    }

    /// Hub base URL this guard points at. A disabled guard reports the built-in default, not
    /// `AIRBUG_HUB`, because the disabled path resolves nothing.
    pub fn hub_url(&self) -> &str {
        &self.resolved.hub
    }

    /// OTLP/HTTP endpoint this guard points at. A disabled guard reports the built-in default, not
    /// `OTEL_EXPORTER_OTLP_ENDPOINT`.
    pub fn otlp_endpoint(&self) -> &str {
        &self.resolved.otlp_endpoint
    }

    /// Base endpoint for [`airbug_otel::export_profiles_http`]. A disabled guard reports the
    /// built-in default.
    ///
    /// The exporter appends `/v1development/profiles` itself.
    pub fn profiles_endpoint(&self) -> &str {
        &self.resolved.profiles_endpoint
    }

    /// Flush queued error events with the default budget.
    pub fn flush(&self) -> Result<(), DashboardError> {
        if let Some(errors) = &self.errors {
            errors.flush()?;
        }
        Ok(())
    }

    /// Flush error events and shut the telemetry providers down without
    /// waiting for the guard to drop. Both are attempted; the first failure is returned.
    pub fn shutdown(mut self) -> Result<(), DashboardError> {
        let mut failed: Option<DashboardError> = None;
        if let Some(errors) = self.errors.take()
            && let Err(error) = errors.flush_timeout(Duration::from_secs(2))
        {
            failed = Some(error.into());
        }
        if let Some(telemetry) = self.telemetry.take()
            && let Err(error) = telemetry.shutdown()
        {
            let _ = failed.get_or_insert(error.into());
        }
        failed.map_or(Ok(()), Err)
    }
}

impl fmt::Debug for DashboardGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DashboardGuard")
            .field("enabled", &self.resolved.enabled)
            .field("tracing_installed", &self.tracing_installed)
            .field("hub", &self.resolved.hub)
            .field("otlp_endpoint", &self.resolved.otlp_endpoint)
            .finish()
    }
}

/// Failure to configure or install dashboard mode.
#[derive(Debug, thiserror::Error)]
pub enum DashboardError {
    /// The OpenTelemetry providers could not be installed.
    #[error("telemetry: {0}")]
    Telemetry(#[from] TelemetryError),
    /// The error reporter could not be installed.
    #[error("error reporting: {0}")]
    Errors(#[from] TransportError),
    /// An address or option from the builder or the environment is invalid.
    #[error("dashboard mode: {0}")]
    Config(String),
}

#[derive(Debug, Clone)]
struct Resolved {
    enabled: bool,
    service: String,
    environment: Option<String>,
    release: Option<String>,
    hub_id: Option<String>,
    hub: String,
    otlp_endpoint: String,
    profiles_endpoint: String,
    errors_endpoint: String,
}

fn clean(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn enabled_from_env(env: &dyn Fn(&str) -> Option<String>) -> bool {
    match env(MODE_ENV).map(|value| value.trim().to_ascii_lowercase()) {
        Some(value) => !matches!(value.as_str(), "" | "0" | "false" | "off" | "no"),
        None => false,
    }
}

fn normalize_hub(raw: String) -> Result<String, DashboardError> {
    let base = raw.trim().trim_end_matches('/');
    if !base.starts_with("http://") || base.len() <= "http://".len() {
        return Err(DashboardError::Config(format!(
            "hub URL must be http://host:port (the hub is local-only), got `{raw}`"
        )));
    }
    Ok(base.to_string())
}

fn normalize_endpoint(raw: String, what: &str) -> Result<String, DashboardError> {
    let base = raw.trim().trim_end_matches('/');
    if !(base.starts_with("http://") || base.starts_with("https://")) || base.ends_with("://") {
        return Err(DashboardError::Config(format!(
            "{what} must be an http:// or https:// URL, got `{raw}`"
        )));
    }
    Ok(base.to_string())
}

fn install_tracing() -> bool {
    use tracing_subscriber::layer::SubscriberExt;

    // `RUST_LOG` decides which events reach the dashboard; without it the
    // mode forwards everything so debug/trace logs are not silently lost.
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("trace"));
    let subscriber = tracing_subscriber::registry()
        .with(filter)
        .with(airbug_otel::tracing_layer());
    tracing::subscriber::set_global_default(subscriber).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn resolve(dashboard: Dashboard, pairs: &[(&str, &str)]) -> Result<Resolved, DashboardError> {
        let env: HashMap<String, String> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        dashboard.resolve_with(&|key| env.get(key).cloned())
    }

    #[test]
    fn off_without_launch_flag() {
        let resolved = resolve(Dashboard::new(), &[]).unwrap();
        assert!(!resolved.enabled);
        assert_eq!(resolved.service, DEFAULT_SERVICE_NAME);
    }

    #[test]
    fn launch_flag_enables_and_derives_endpoints() {
        let resolved = resolve(Dashboard::new().service("checkout"), &[(MODE_ENV, "1")]).unwrap();
        assert!(resolved.enabled);
        assert_eq!(resolved.service, "checkout");
        assert_eq!(resolved.hub, DEFAULT_HUB_URL);
        assert_eq!(resolved.otlp_endpoint, DEFAULT_OTLP_ENDPOINT);
        assert_eq!(
            resolved.errors_endpoint,
            "http://127.0.0.1:8790/api/v1/errors"
        );
    }

    #[test]
    fn explicit_values_win_over_environment() {
        let resolved = resolve(
            Dashboard::new()
                .enabled(true)
                .service("api")
                .hub("http://127.0.0.1:9000"),
            &[
                (MODE_ENV, "0"),
                ("OTEL_SERVICE_NAME", "from-env"),
                ("AIRBUG_HUB", "http://127.0.0.1:9999"),
            ],
        )
        .unwrap();
        assert!(resolved.enabled);
        assert_eq!(resolved.service, "api");
        assert_eq!(resolved.hub, "http://127.0.0.1:9000");
        assert_eq!(
            resolved.errors_endpoint,
            "http://127.0.0.1:9000/api/v1/errors"
        );
    }

    #[test]
    fn trailing_slashes_are_normalized() {
        let resolved = resolve(
            Dashboard::new().enabled(true).hub("http://127.0.0.1:9000/"),
            &[],
        )
        .unwrap();
        assert_eq!(resolved.hub, "http://127.0.0.1:9000");
        assert_eq!(
            resolved.errors_endpoint,
            "http://127.0.0.1:9000/api/v1/errors"
        );
    }

    #[test]
    fn environment_overrides_are_honoured() {
        let resolved = resolve(
            Dashboard::new().enabled(true),
            &[
                ("AIRBUG_HUB", "http://127.0.0.1:9911"),
                ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://127.0.0.1:9912"),
                ("AIRBUG_ERR_ENDPOINT", "http://127.0.0.1:9911/issues"),
                ("AIRBUG_PROFILES_HTTP_ENDPOINT", "http://127.0.0.1:9913"),
                ("OTEL_SERVICE_NAME", "orders"),
                ("AIRBUG_ENVIRONMENT", "staging"),
                ("AIRBUG_RELEASE", "1.2.3"),
                ("AIRBUG_HUB_ID", "hub-1"),
            ],
        )
        .unwrap();
        assert_eq!(resolved.hub, "http://127.0.0.1:9911");
        assert_eq!(resolved.otlp_endpoint, "http://127.0.0.1:9912");
        assert_eq!(resolved.profiles_endpoint, "http://127.0.0.1:9913");
        assert_eq!(resolved.errors_endpoint, "http://127.0.0.1:9911/issues");
        assert_eq!(resolved.service, "orders");
        assert_eq!(resolved.environment.as_deref(), Some("staging"));
        assert_eq!(resolved.release.as_deref(), Some("1.2.3"));
        assert_eq!(resolved.hub_id.as_deref(), Some("hub-1"));
    }

    #[test]
    fn non_http_hub_is_rejected() {
        let error = resolve(
            Dashboard::new().enabled(true).hub("https://hub.example"),
            &[],
        )
        .unwrap_err();
        assert!(matches!(error, DashboardError::Config(_)));
    }

    #[test]
    fn off_skips_validation() {
        let resolved = resolve(
            Dashboard::new(),
            &[(MODE_ENV, "0"), ("AIRBUG_HUB", "not-a-url")],
        )
        .unwrap();
        assert!(!resolved.enabled);
    }

    #[test]
    fn disabled_init_installs_nothing() {
        let guard = Dashboard::new().enabled(false).init().unwrap();
        assert!(!guard.is_enabled());
        assert!(!guard.tracing_installed());
        assert!(guard.flush().is_ok());
    }
}
