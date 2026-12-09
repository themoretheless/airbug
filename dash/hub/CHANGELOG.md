# Changelog

## Unreleased

## 0.12.1

- Dependency refresh: `serde_json` 1.0.157 replaces the affected 1.0.154 (RUSTSEC-2026-0649, -0650, -0659); the workspace lockfile pins the non-yanked `serde` 1.0.230.

## 0.12.0

- Adopted `airbug` (`unit`) mocks, `CallSequence`, `CompletionBarrier`, property shrinking, and canonical JSON snapshots for `HubApp` / `IssueStore` / `SymbolStore` / `StreamHub` testing (`tests/unit_service_adoption.rs`).
- Debug symbol server, symbolication lookup, and Relay-style PII scrubbing/upstream forwarding (`symbols.rs`).
- Streaming benchmark progress transports (`stream.rs`: WebSocket, SSE, HTTP fragments, GraphQL subscriptions, JSONL) with bounded timeouts and integration tests (`tests/symbols_and_streams.rs`).
- Multi-target and matrix sessions merge their per-cell `run.json` into one run explorer (ids and process numbers are offset per cell).
- `cargo airbug up` injects `AIRBUG_DASHBOARD=1` and `AIRBUG_HUB` into stack resources, so applications using `airbug-dashboard` report without extra flags.

## 0.11.0

- Version aligned with the rest of the airbug workspace: every package is 0.11.0 from here on.

- The test runner moved out of the hub into `airbug-testrun`, run by `cargo airbug test`; `airbug-hub test` is gone and the hub only reads runs. Reruns start the CLI (`AIRBUG_CLI`, else `cargo-airbug` next to the hub or on `PATH`).
- One run page `#/run/<id>` (Results / Output / Signals / Compare) for test and bench runs; `GET /api/v1/run?id=`, `/runs/<id>/files/`, `bench/compare?baseline=`.

- Add Test & bench runs: live case counts, launch history, filters, output, nested steps, comparisons and safe attachment downloads from existing Airbug diagnostics.

- `airbug-hub test` (`cargo airbug test`): wraps `cargo test`, lists tests first for a real
  progress bar, and writes a live run to `.airbug/runs/<run_id>/` (manifest, progress,
  `airbug.test-report/1` report, output log, `airbug::report` events, self-contained
  `index.html`). Crashed test binaries mark their unfinished tests `not_run`.
- `GET /api/v1/runs` — one timeline for test and bench runs; `GET /api/v1/runs/:id|latest`
  — per-test detail with new failures / fixed / removed vs the previous run, status history
  and flaky tests; `GET /runs/:id/*` serves run files.
- `airbug-hub test --nextest`: runs `cargo nextest run` and parses its list JSON and status
  lines into the same report (retries → flaky). `--run-id`, `--rerun-of` for linked runs.
- `POST /api/v1/runs/:id/rerun` and the "Rerun failed" / "Run again" buttons; test run
  detail gains `rerun` (supported, failed count, equivalent commands).
- `GET /api/v1/bench/compare` and a Now card: newest bench run vs the previous comparable
  run (or baseline vs candidate), via `airbug_bench::analysis::compare`.
- Dashboard reorganised around runs: Now · Runs · Tests · Bench · Issues · Logs · Metrics ·
  System. Old `#/overview`, `#/unit`, `#/mon`… routes redirect. No external fonts.

## 0.6.1

- Issue occurrence history (`issue_events`, capped); detail returns `events`
- Smoke coverage for resolve / ignore / reopen

## 0.6.0

- Initial family-aligned 0.6.0 release
