# dashboard

Application-side **dashboard mode** for the airbug monorepo: one call points
traces, metrics, logs, panics, and errors at a local `airbug-hub`.

Package: `airbug-dashboard`. Dashboard: `http://127.0.0.1:8790/`.

## What it does

`airbug_dashboard::init("my-service")` installs:

- OpenTelemetry traces, metrics, and logs over OTLP/HTTP (`:4318`);
- `airbug-err` panic and error reporting (`POST /api/v1/errors`);
- a `tracing` subscriber with `airbug_otel::tracing_layer()` when the process
  has no global subscriber yet.

The mode is **opt-in at launch time**:

```sh
# terminal A — hub + OTLP collector
cargo run -p airbug-hub -- serve --root . --collector

# terminal B — the application in dashboard mode
AIRBUG_DASHBOARD=1 cargo run -p my-app
```

or start the application from `.airbug/stack.json` with `cargo airbug up`,
which injects `AIRBUG_DASHBOARD=1` and the hub addresses automatically.

Without `AIRBUG_DASHBOARD=1` (or with `AIRBUG_DASHBOARD=0`) `init` returns a
disabled guard: nothing is installed, no ports are contacted, and production
launches are unaffected.

## Usage

```rust
use airbug_dashboard::airbug_otel;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dashboard = airbug_dashboard::init("checkout-api")?;

    airbug_otel::in_span("checkout", "handle", || {
        airbug_otel::log_info("checkout", "order accepted");
        airbug_otel::add_counter("checkout", "orders", 1, &[]);
    });

    dashboard.shutdown()?; // flush errors and telemetry before exit
    Ok(())
}
```

Builder overrides for everything the environment does not cover:

```rust
let dashboard = airbug_dashboard::Dashboard::new()
    .service("checkout-api")
    .environment("staging")
    .release("1.2.3")
    .hub("http://127.0.0.1:8790")
    .otlp_endpoint("http://127.0.0.1:4318")
    .init()?;
```

If the application already installs its own `tracing` subscriber, call
`.tracing(false)` and add `airbug_otel::tracing_layer()` to that subscriber;
otherwise `DashboardGuard::tracing_installed` reports `false`.

## Environment

| Variable | Default | Meaning |
|----------|---------|---------|
| `AIRBUG_DASHBOARD` | unset (off) | `1` turns the mode on; `0` turns it off |
| `AIRBUG_HUB` | `http://127.0.0.1:8790` | Hub base URL; error ingest is derived from it |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | `http://127.0.0.1:4318` | OTLP/HTTP collector |
| `AIRBUG_ERR_ENDPOINT` | `{hub}/api/v1/errors` | Error ingest endpoint |
| `AIRBUG_PROFILES_HTTP_ENDPOINT` | OTLP endpoint | Profiles base endpoint |
| `OTEL_SERVICE_NAME` | `airbug-app` | `service.name` |
| `AIRBUG_ENVIRONMENT` | unset | `deployment.environment.name` |
| `AIRBUG_RELEASE` | unset | `service.version` and release-health key |
| `AIRBUG_HUB_ID` | unset | Routes errors to the intended hub (`airbug up` injects it) |

The hub must be an `http://` URL: it is a local-only developer tool.

With the mode off (`AIRBUG_DASHBOARD=0`, or `enabled(false)`), none of these are
resolved, so `DashboardGuard::hub_url`, `otlp_endpoint` and `profiles_endpoint`
report the built-in defaults.

## Where to look in the hub

| Signal | Page |
|--------|------|
| Traces, service map, critical path | `/#/traces` |
| Metrics (RED, Prometheus `/metrics`) | `/#/metrics` |
| Logs | `/#/logs` |
| Profiles | `/#/profiles` |
| Panics and errors | `/#/issues` |

Test and benchmark runs are separate: `cargo airbug test` and
`cargo airbug bench` write to the same hub through the run store.

## Example

```sh
cargo run -p airbug-hub -- serve --root . --collector
AIRBUG_DASHBOARD=1 cargo run -p airbug-dashboard --example app
```

The example emits a span, a counter, a log, a `tracing` event, an error, and a
profile batch, then shuts down cleanly.

## Tests

```sh
cargo test -p airbug-dashboard
```
