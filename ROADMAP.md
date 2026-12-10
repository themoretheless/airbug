# Airbug roadmap

The single plan for the whole monorepo.

Last reviewed: 2026-12-11.

## Implemented

- **`test` & `test/containers`**: native runner, TestOps taxonomy (`epic`, `feature`, `story`, `severity`, `owner`), steps & attachments, defect classification (`product_bug`, `test_bug`, `infrastructure`, `flaky`, `quarantined`), generic mocks (`#[airbug_test::mock]`), property testing (`#[airbug_test::property]` + persistent corpus), inline/file/redacted snapshots (`assert_inline_snapshot!`, `assert_json_snapshot!`), `#[airbug_test::timeout]` / `#[airbug_test::flaky]` / `#[airbug_test::fixture]`, randomized execution order, and `airbug-hub` service adoption (`dash/hub/tests/unit_service_adoption.rs`).
- **`bench` & `cargo-airbug-bench`**: `#[bench(fixture = ...)]`, `Seeded::from_env_or`, hardware/OS/statistical telemetry (`perf`, `simd`, `cpuid`, `overhead`, `outliers`, `normality`, `anscombe`, `build_info`, `streaming`), curated workload catalog (`#22–1000` including lock-free & post-quantum crypto), 14 CI provider templates, matrix presets, bench projects living in separate git repositories measured as one session (`cargo airbug-bench bench --manifest-path`, checked by `bench/scripts/test-multi-repo-session.py` in CI), Linux `perf_event_open` + sysfs RAPL/thermal/cpufreq probing, Windows `CallNtPowerInformation` + `K32GetProcessMemoryInfo`, Apple Silicon M4 Max `thread_selfcounts` (`hw.instructions`, `hw.cycles`) + live `cpu_khz` probing, and physical Apple M4 Max Metal GPU + native `winit` display verification (`bench/integrations/forma`).
- **`dash/client` (`airbug-dashboard`)**: one-call dashboard mode for applications — opt-in `AIRBUG_DASHBOARD=1`, OTLP traces/metrics/logs + `airbug-err` reporting, `tracing` bridge, profiles endpoint, explicit `Dashboard::shutdown` reporting the first flush/telemetry failure, and `cargo airbug up` env injection (`AIRBUG_DASHBOARD`, `AIRBUG_HUB`) for stack resources.
- **`dash/hub`, `otel`, `err`, `mon`, `run`, `cli`**: unified `cargo airbug` CLI (`test`, `bench`, `serve`, `up`, `status`), built-in Rust OTLP HTTP (`:4318`) & gRPC (`:4317`) collector for Traces, Metrics, Logs, and Profiles, Critical Path Waterfall & Service Map, interactive Flamechart, Prometheus `/metrics` + OpenMetrics export, zPages (`/api/v1/zpages/tracez`), TestOps Analytics & Defect Triage UI, `.NET Aspire` local orchestrator (`cargo airbug up` + `#/resources`), Sentry Envelope/Store ingest (`POST /api/{id}/envelope/`, `/api/{id}/store/`) + symbolication (`#/symbols`) + Release Health sessions, live SSE streaming (`/api/v1/stream`), and interactive live benchmark progress, peer matrix, and run comparison UI.
- **Release & Multi-OS CI**: `airbug-bench` (family), `airbug-dashboard` and `airbug-hub` released at `0.13.0` while the other crates stay at `0.12.1`, `Release` workflow (`.github/workflows/release.yml`), `Publish dry-run` workflow (`.github/workflows/publish-dry-run.yml`) running a full publish dry-run for `airbug-macros`, `airbug-bench-macros`, `airbug-run`, `airbug-err` and `airbug-otel`, plus `cargo package --list` file checks for `airbug-test`, `airbug-bench`, `airbug-dashboard` and `cargo-airbug-bench`, and full multi-OS GitHub Actions CI matrix (`ubuntu-latest`, `macos-latest`, `windows-latest` across Rust `1.96.0` and `stable`, plus `worker-pool-miri`, `pilot-matrix`, `airbug-mon`, `airbug-otel`, `airbug-err`, `report`).

## Open benchmark validation and parity

- [x] Verify the generated benchmark HTML in a browser: chart rendering and readability, hover details, and navigation between summary and case views. CI exercises report generation and DOM behavior; see [validation evidence](bench/docs/VALIDATION.md).
- [ ] Close imported group inheritance gaps identified in the [benchmark guide](bench/README.md).
  - [x] Allocator defaults cross imported groups. The suite default travels as an erased
    `ThreadPhaseTracker` through `Suite::with_allocator_defaults` and counts the plain synchronous
    registrations (`bench`, `bench_with_input`, `bench_with_owned_input`, `bench_batched`,
    `bench_batched_ref`) in the imported group; threaded and asynchronous imported cases keep their
    registration and fail measurement validation with `alloc.registration_error` instead of dropping
    the default, so `--list` still prints them.
    Covered by `bench/tests/allocated_suite.rs` and by a two-crate fixture in
    `bench/scripts/test-cargo-bench.py`.
  - [ ] `setup_thread` defaults stay rejected at expansion: the child cannot know whether the setup
    closure is `Fn` or `FnMut`, nor whether its counters are shared, and both change the generated shape.
  - [ ] Argument-dependent counter closures stay rejected at expansion: passing them across a crate
    boundary needs input erasure with `I: 'static`, which cannot be branched inside dead generated code.
- [ ] Wrap console report prose to the terminal width. `bench/scripts/terminal-acceptance.py` measures
    236-character summary notes spilling at 80 columns; the same strings feed Markdown and HTML, where the
    browser reflows them, so the fix needs a width-aware text path rather than shorter notes.

## Where finished work is recorded

- Changelogs: [bench/CHANGELOG.md](bench/CHANGELOG.md), [test/CHANGELOG.md](test/CHANGELOG.md), [test/containers/CHANGELOG.md](test/containers/CHANGELOG.md), [dash/hub/CHANGELOG.md](dash/hub/CHANGELOG.md), [dash/client/CHANGELOG.md](dash/client/CHANGELOG.md), [err/CHANGELOG.md](err/CHANGELOG.md), [mon/CHANGELOG.md](mon/CHANGELOG.md), [otel/CHANGELOG.md](otel/CHANGELOG.md), [run/CHANGELOG.md](run/CHANGELOG.md).
- Scenario & validation docs: [bench/docs/FEATURES.md](bench/docs/FEATURES.md), [bench/docs/VALIDATION.md](bench/docs/VALIDATION.md), [test/PILOT.md](test/PILOT.md).
