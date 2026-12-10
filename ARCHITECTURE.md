# Airbug architecture

Local developer toolkit (not hosted SaaS). Domains live in folders; packages are `airbug-<role>` (plus `cargo-airbug` and `cargo-airbug-bench` for the cargo subcommands).

## Composition roots

| Binary | Root | Notes |
|--------|------|-------|
| `airbug-hub` | `HubApp` in `dash/hub` | Injects `IssueStore`, built-in OTLP HTTP/gRPC receiver, paths, webhook |
| `cargo-airbug-bench` | `bench/cli` | Clap → action modules |
| `cargo-airbug` | `cli` | Runs tests in-process (`airbug-testrun`); hands `serve` / `up` / `status` to the hub and `bench` to the bench CLI |
| `airbug-mon` | `mon/src/main.rs` | Channels + sampler + SQLite writer; egui `MonApp` behind the `gui` feature |

Libraries (`airbug-test`, `airbug-bench`, `airbug-err`, `airbug-otel`) expose builders/traits; they do not install a global `tracing` subscriber (`airbug-otel` provides an opt-in `TracingOtelLayer` via `airbug_otel::tracing_layer()`). `airbug-dashboard` is the opt-in application facade: it installs the OTel providers plus `airbug-err`, and adds a `tracing` bridge layer when the process has no global subscriber yet.

## Error conventions

- **Libraries:** typed `thiserror` enums (`HubError`, `TransportError`, `BenchError`, `TelemetryError`).
- **Binaries:** `tracing` + typed/`anyhow`-style `?` at the edge.
- **Hub JSON errors:** `{ "ok": false, "error": "<message>" }` only.

## Contracts

| Contract | Version field | Notes |
|----------|---------------|-------|
| `airbug_err::Event` | `schema_version` (u32, default 1) | Hub rejects unsupported majors |
| Runs | `schema` in `manifest.json` (`airbug.run/1`) | `airbug-run`: model + store under `.airbug/runs/<id>/`; test runs live there; `cargo airbug-bench` (`run`, `matrix`, `bench`, `git-compare`, `resume`) announces its session there (manifest `artifacts` points at its output directory, served at `/runs/<id>/files/`) |
| Bench runs | filesystem `run.json` trees under `.airbug-bench` | Scanned only when no announcement exists |

## Threat model

Hub binds **`127.0.0.1` only**. Issue webhooks accept **`http://` only**. See [SECURITY.md](SECURITY.md).

## Artifact paths

```text
.airbug-bench/                 # bench store (runs, baselines)
dash/collector/data/           # OTLP file export (traces.json, metrics.json, logs.json, profiles.json + .1..3 backups)
dash/hub/data/issues.sqlite    # error issues (with trace_id/span_id correlation)
.airbug/runs/<run_id>/         # runs written by `cargo airbug test` and bench sessions, read by the hub
~/.local/share/airbug-mon/     # mon history (platform-specific)
```

## Logging

Binary roots install `tracing_subscriber` with `RUST_LOG` / `AIRBUG_LOG` env filters. Libraries may emit `tracing` events; they never force a global subscriber.
