#!/usr/bin/env python3
"""One live session over a list of bench projects in separate git repositories, and the
case-set contract that keeps `run --plan` variants on a single workload."""
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
CLI = ["cargo", "run", "--offline", "--locked", "--manifest-path", str(ROOT / "Cargo.toml"),
       "-p", "cargo-airbug-bench", "--"]
PROJECTS = {
    "a": ("sum", "v.iter().sum::<u64>()"),
    "b": ("sort", "v.sort_unstable()"),
    "c": ("hash", "v.iter().fold(0u64, |h, x| (h ^ x).wrapping_mul(1099511628211))"),
}

with tempfile.TemporaryDirectory(prefix="airbug-multi-repo-") as directory:
    root = Path(directory)
    for name, (case, body) in PROJECTS.items():
        member = root / f"proj-{name}"
        (member / "benches").mkdir(parents=True)
        subprocess.run(["git", "init", "-q"], cwd=member, check=True, capture_output=True)
        (member / "Cargo.toml").write_text(f'''[package]
name = "proj-{name}"
version = "0.1.0"
edition = "2021"
[dev-dependencies]
airbug-bench = {{ path = {json.dumps(str(ROOT / 'bench'))} }}
[[bench]]
name = "bench_{name}"
harness = false
[package.metadata.airbug_bench]
targets = ["bench_{name}"]
''', encoding="utf-8")
        (member / "benches" / f"bench_{name}.rs").write_text(f'''use airbug_bench::{{DropPolicy, Suite}};
fn main() -> airbug_bench::Result<()> {{
    let mut s = Suite::new("proj-{name}");
    for size in [64, 256] {{
        s.bench_with_input(
            &format!("{case}/{{size}}"),
            move || (0..size).collect::<Vec<u64>>(),
            |v| {body},
            DropPolicy::InsideTiming,
        )
        .parameter("elements", size);
    }}
    s.main()
}}
''', encoding="utf-8")
    (root / "Cargo.toml").write_text(
        '[workspace]\nresolver = "2"\nmembers = ["proj-a", "proj-b", "proj-c"]\n', encoding="utf-8")
    for name in PROJECTS:
        member = root / f"proj-{name}"
        top = subprocess.run(["git", "rev-parse", "--show-toplevel"], cwd=member, check=True,
                             capture_output=True, text=True).stdout.strip()
        assert Path(top).resolve() == member.resolve(), top

    env = {k: v for k, v in os.environ.items() if not k.startswith("AIRBUG_BENCH_")}
    env.update(AIRBUG_DASHBOARD="1", AIRBUG_BENCH_HISTORY="0",
               CARGO_TARGET_DIR=str(ROOT / "target" / "parity-external"))

    def call(command, success=True):
        result = subprocess.run(command, cwd=root, env=env, capture_output=True, text=True,
                                encoding="utf-8")
        assert (result.returncode == 0) == success, result.stdout + result.stderr
        return result.stdout + result.stderr

    out = root / "session"
    listed = call([*CLI, "bench", "--manifest-path", str(root / "Cargo.toml"),
                   "--output", str(out), "--repetitions", "2", "--", "--json"])
    assert listed.count("Saved ") == len(PROJECTS), listed
    children = sorted(p for p in out.iterdir() if p.is_dir())
    assert [p.name for p in children] == [f"{i}-proj-{n}-bench_{n}" for i, n in enumerate(PROJECTS)], children
    for child, name in zip(children, PROJECTS):
        saved = json.loads((child / "run.json").read_text(encoding="utf-8"))
        assert json.loads((child / "status-final.json").read_text(encoding="utf-8"))["state"] == "complete"
        assert [c["id"] for c in saved["cases"]] == [f"proj-{name}/{PROJECTS[name][0]}/64",
                                                    f"proj-{name}/{PROJECTS[name][0]}/256"], saved["cases"]
        assert len({o["process"] for o in saved["observations"]}) == 2, saved["observations"]
    sessions = list((root / ".airbug" / "runs").glob("bench-*"))
    assert len(sessions) == 1, sessions
    progress = json.loads((sessions[0] / "progress.json").read_text(encoding="utf-8"))
    assert progress["state"] == "passed", progress
    assert (progress["totals"]["completed"], progress["totals"]["total"]) == (6, 6), progress

    # Variants of one plan must measure the same cases: two different projects are rejected.
    executables = {}
    for name in PROJECTS:
        builds = call(["cargo", "bench", "--offline", "--manifest-path",
                       str(root / f"proj-{name}" / "Cargo.toml"), "--no-run", "--message-format=json"])
        executables[name] = next(json.loads(line)["executable"] for line in builds.splitlines()
                                 if json.loads(line).get("executable"))
    plan = root / "plan.json"
    plan.write_text(json.dumps({
        "candidate": {"path": executables["a"], "args": ["--json"], "cwd": str(root / "proj-a")},
        "baseline": {"path": executables["b"], "args": ["--json"], "cwd": str(root / "proj-b")},
        "repetitions": 2, "protocol": True,
    }), encoding="utf-8")
    rejected = call([*CLI, "run", "--plan", str(plan), "--output", str(root / "mixed")], success=False)
    assert "worker cases/contracts or disabled cases changed across processes" in rejected, rejected

print("Multi-repo session: one announced session, per-project run.json and totals, mixed-case plan rejected")