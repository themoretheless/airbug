# Airbug roadmap

The single plan for the whole monorepo.

Last reviewed: 2026-12-09.

## Implemented

- **`unit` & `unit/containers`**: native runner, TestOps taxonomy (`epic`, `feature`, `story`, `severity`, `owner`), steps & attachments, defect classification (`product_bug`, `test_bug`, `infrastructure`, `flaky`, `quarantined`), generic mocks (`#[airbug::mock]`), property testing (`#[airbug::property]` + persistent corpus), inline/file/redacted snapshots (`assert_inline_snapshot!`, `assert_json_snapshot!`), `#[airbug::timeout]` / `#[airbug::flaky]` / `#[airbug::fixture]`, randomized execution order, and `airbug-hub` service adoption (`dash/hub/tests/unit_service_adoption.rs`).
- **`bench` & `cargo-airbug-bench`**: `#[bench(fixture = ...)]`, `Seeded::from_env_or`, hardware/OS/statistical telemetry (`perf`, `simd`, `cpuid`, `overhead`, `outliers`, `normality`, `anscombe`, `build_info`, `streaming`), curated workload catalog (`#22–1000` including lock-free & post-quantum crypto), 14 CI provider templates, matrix presets, Linux `perf_event_open` + sysfs RAPL/thermal/cpufreq probing, Windows `CallNtPowerInformation` + `K32GetProcessMemoryInfo`, Apple Silicon M4 Max `thread_selfcounts` (`hw.instructions`, `hw.cycles`) + live `cpu_khz` probing, and physical Apple M4 Max Metal GPU + native `winit` display verification (`bench/integrations/forma`).
- **`dash/client` (`airbug-dashboard`)**: one-call dashboard mode for applications — opt-in `AIRBUG_DASHBOARD=1`, OTLP traces/metrics/logs + `airbug-err` reporting, `tracing` bridge, profiles endpoint, and `cargo airbug up` env injection (`AIRBUG_DASHBOARD`, `AIRBUG_HUB`) for stack resources.
- **`dash/hub`, `otel`, `err`, `mon`, `run`, `cli`**: unified `cargo airbug` CLI (`test`, `bench`, `serve`, `up`, `status`), built-in Rust OTLP HTTP (`:4318`) & gRPC (`:4317`) collector for Traces, Metrics, Logs, and Profiles, Critical Path Waterfall & Service Map, interactive Flamechart, Prometheus `/metrics` + OpenMetrics export, zPages (`/api/v1/zpages/tracez`), TestOps Analytics & Defect Triage UI, `.NET Aspire` local orchestrator (`cargo airbug up` + `#/resources`), Sentry Envelope/Store ingest (`POST /api/{id}/envelope/`, `/api/{id}/store/`) + symbolication (`#/symbols`) + Release Health sessions, live SSE streaming (`/api/v1/stream`), and interactive live benchmark progress, peer matrix, and run comparison UI.
- **Release & Multi-OS CI**: all workspace crates aligned at `0.12.0`, `Release` workflow (`.github/workflows/release.yml`), `Publish dry-run` workflow (`.github/workflows/publish-dry-run.yml`) validating `airbug-macros`, `airbug-bench-macros`, `airbug-run`, `airbug-err`, `airbug-otel`, `airbug-dashboard`, `airbug`, `airbug-bench`, and `cargo-airbug-bench`, and full multi-OS GitHub Actions CI matrix (`ubuntu-latest`, `macos-latest`, `windows-latest` across Rust `1.96.0` and `stable`, plus `worker-pool-miri`, `pilot-matrix`, `airbug-mon`, `airbug-otel`, `airbug-err`, `report`).

## Open benchmark validation and parity

- [x] Verify the generated benchmark HTML in a browser: chart rendering and readability, hover details, and navigation between summary and case views. CI exercises report generation and DOM behavior; see [validation evidence](bench/docs/VALIDATION.md).
- [ ] Close imported group inheritance gaps identified in the [benchmark guide](bench/README.md): allocator and setup-thread defaults, and argument-dependent counters. Verify inheritance and explicit overrides across crate boundaries.

## Where finished work is recorded

- Changelogs: [bench/CHANGELOG.md](bench/CHANGELOG.md), [unit/CHANGELOG.md](unit/CHANGELOG.md), [unit/containers/CHANGELOG.md](unit/containers/CHANGELOG.md), [dash/hub/CHANGELOG.md](dash/hub/CHANGELOG.md), [err/CHANGELOG.md](err/CHANGELOG.md), [mon/CHANGELOG.md](mon/CHANGELOG.md), [otel/CHANGELOG.md](otel/CHANGELOG.md), [run/CHANGELOG.md](run/CHANGELOG.md).
- Scenario & validation docs: [bench/docs/FEATURES.md](bench/docs/FEATURES.md), [bench/docs/VALIDATION.md](bench/docs/VALIDATION.md), [unit/PILOT.md](unit/PILOT.md).
