# Changelog

## Unreleased

## 0.12.1

- Dependency refresh: `serde_json` 1.0.157 replaces the affected 1.0.154 (RUSTSEC-2026-0649, -0650, -0659); the workspace lockfile pins the non-yanked `serde` 1.0.230.

## 0.12.0

- Version aligned with the rest of the airbug workspace: every package is 0.12.0 from here on.

## 0.11.0

- Version aligned with the rest of the airbug workspace: every package is 0.11.0 from here on.

- The run format (`airbug.run/1` manifests, progress, `airbug.test-report/1` reports) and the store under `.airbug/runs/<id>/`: atomic writes, bounded reads, listing and pruning by kind.
- `hub`: probe whether a hub serves a root and build the address of a run page.
