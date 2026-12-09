# Changelog

## 0.12.1

- Version aligned with the rest of the airbug workspace at 0.12.1: `airbug-err` and `airbug-otel` carry the `serde_json` 1.0.157 fix and the non-yanked `serde` 1.0.230. No functional change.

## 0.12.0

### Added

- `airbug_dashboard::init` / `Dashboard` builder: one call installs OTLP
  traces, metrics, logs, `airbug-err` reporting, and a `tracing` bridge
  pointed at a local `airbug-hub`.
- Launch-time mode switch `AIRBUG_DASHBOARD=1` (`0` disables); disabled calls
  install nothing and contact no ports.
- `DashboardGuard` with `flush`, `shutdown`, endpoint accessors, and
  `tracing_installed` diagnostics.
- `examples/app.rs`: a runnable service that fills Traces, Metrics, Logs,
  Profiles, and Issues.
- `cargo airbug up` now injects `AIRBUG_DASHBOARD=1` and `AIRBUG_HUB` into
  every `.airbug/stack.json` resource, so stack applications need no extra
  flags.
