# Changelog

## 0.11.0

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
