//! Integration smoke: serve → status → ingest → issues.
use std::{
    io::{Read, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn hub_bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_airbug-hub"));
    cmd.stdout(Stdio::null()).stderr(Stdio::null());
    cmd
}

/// The `cargo-airbug` binary that runs tests, next to the hub's own. Cargo builds only this
/// package's binaries for its integration tests, so it is built on first use.
fn cli_bin() -> PathBuf {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BUILT
        .get_or_init(|| {
            let hub = Path::new(env!("CARGO_BIN_EXE_airbug-hub"));
            let cli = hub.with_file_name(format!("cargo-airbug{}", std::env::consts::EXE_SUFFIX));
            let mut build = Command::new(env!("CARGO"));
            build.args(["build", "--locked", "-p", "cargo-airbug"]);
            if hub.parent().and_then(Path::file_name) == Some("release".as_ref()) {
                build.arg("--release");
            }
            let status = build
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .status()
                .expect("cargo build -p cargo-airbug");
            assert!(status.success() && cli.is_file(), "no {}", cli.display());
            cli
        })
        .clone()
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn http(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let body_bytes = body.unwrap_or("").as_bytes();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n");
    if body.is_some() {
        req.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body_bytes.len()
        ));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    if !body_bytes.is_empty() {
        stream.write_all(body_bytes).unwrap();
    }
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).unwrap();
    let text = String::from_utf8_lossy(&buf);
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    // Only the first blank line ends the headers: a body checked out with CRLF (Windows)
    // has its own `\r\n\r\n`.
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .unwrap_or("")
        .to_string();
    (status, body)
}

/// Read a top-level string field out of a JSON response body.
///
/// Every id and path here goes through the parser rather than a `split('"')`: a Windows
/// `out_dir` is a verbatim path (`\\?\C:\…`), which the wire encodes with escaped
/// backslashes and a hand-rolled split would hand back still escaped.
fn json_str(body: &str, key: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(body).expect("response should be JSON");
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("{key} should be a string in {body}"))
        .to_string()
}

/// Spawn a hub serving `root` and hand back the port it really owns.
///
/// `free_port` gives the port away before the child binds it, so two tests in this binary can
/// be handed the same one and the loser's hub then exits on a bind error. Talking to the winner
/// would keep the test green until that hub is killed, which resets this test's in-flight
/// request, so a start counts only once the child itself names this root, and a lost port is
/// retried with a fresh one.
fn start_hub(root: &Path) -> (u16, HubProc) {
    let marker = root.file_name().unwrap().to_string_lossy().into_owned();
    for _ in 0..10 {
        let port = free_port();
        let child = hub_bin()
            // Reruns start the CLI; outside tests the CLI sets this when it starts the hub.
            .env("AIRBUG_CLI", cli_bin())
            .args([
                "serve",
                "--root",
                root.to_str().unwrap(),
                "--port",
                &port.to_string(),
            ])
            .spawn()
            .expect("spawn hub");
        let mut hub = HubProc(child);
        if serves_root(&mut hub, port, &marker) {
            return (port, hub);
        }
    }
    panic!("no hub serves {marker}")
}

/// Poll `/api/v1/status` until this exact child reports our root, giving up if it dies first.
fn serves_root(hub: &mut HubProc, port: u16, marker: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if hub.0.try_wait().ok().flatten().is_some() {
            return false;
        }
        if try_get(port, "/api/v1/status").is_some_and(|body| body.contains(marker)) {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}

/// A GET that reports failure instead of panicking, for probing a hub that may not be ours.
fn try_get(port: u16, path: &str) -> Option<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    stream
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .ok()?;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

struct HubProc(Child);

impl Drop for HubProc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn serve_status_ingest_issues() {
    let root: PathBuf = std::env::temp_dir().join(format!("airbug-hub-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("dash/hub/data")).unwrap();

    let (port, _hub) = start_hub(&root);

    let (st, body) = http(port, "GET", "/api/v1/status", None);
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("\"domains\""), "{body}");

    let event1 = r#"{
      "schema_version": 1,
      "event_id": "it-1",
      "timestamp": "2026-01-01T00:00:00.000Z",
      "level": "error",
      "message": "integration boom",
      "fingerprint": ["it:fp"],
      "breadcrumbs": [],
      "tags": {},
      "extra": {},
      "contexts": {}
    }"#;
    let (st, body) = http(port, "POST", "/api/v1/errors", Some(event1));
    assert_eq!(st, 200, "{body}");
    assert!(
        body.contains("\"ok\": true") || body.contains("\"ok\":true"),
        "{body}"
    );
    let issue_id = json_str(&body, "issue_id");

    let event2 = event1
        .replace("it-1", "it-2")
        .replace("2026-01-01T00:00:00.000Z", "2026-01-01T00:00:01.000Z");
    let (st, body) = http(port, "POST", "/api/v1/errors", Some(&event2));
    assert_eq!(st, 200, "{body}");

    let (st, body) = http(port, "GET", &format!("/api/v1/issues/{issue_id}"), None);
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("\"events\""), "{body}");
    assert!(body.contains("it-2"), "{body}");

    let (st, body) = http(
        port,
        "POST",
        &format!("/api/v1/issues/{issue_id}/resolve"),
        Some("{}"),
    );
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("resolved"), "{body}");

    let (st, body) = http(
        port,
        "POST",
        &format!("/api/v1/issues/{issue_id}/ignore"),
        Some("{}"),
    );
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("ignored"), "{body}");

    let (st, body) = http(
        port,
        "POST",
        &format!("/api/v1/issues/{issue_id}/reopen"),
        Some("{}"),
    );
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("unresolved"), "{body}");

    let (st, _) = http(port, "POST", "/api/v1/issues/ISSUE-999/resolve", Some("{}"));
    assert_eq!(st, 404);

    let (st, body) = http(
        port,
        "POST",
        &format!("/api/v1/issues/{issue_id}/nope"),
        Some("{}"),
    );
    assert_eq!(st, 400, "{body}");

    let (st, body) = http(port, "GET", "/api/v1/issues", None);
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("ISSUE-"), "{body}");

    // Legacy alias still works.
    let (st, _) = http(port, "GET", "/api/status", None);
    assert_eq!(st, 200);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn serve_bench_runs_progress_and_run_id_filter() {
    let root: PathBuf =
        std::env::temp_dir().join(format!("airbug-hub-runs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("dash/hub/data")).unwrap();
    std::fs::create_dir_all(root.join("dash/collector/data")).unwrap();

    let (port, _hub) = start_hub(&root);

    let (st, status_body) = http(port, "GET", "/api/v1/status", None);
    assert_eq!(st, 200, "{status_body}");
    let hub_id = json_str(&status_body, "hub_id");
    assert!(!hub_id.is_empty());

    let (st, status2) = http(port, "GET", "/api/v1/status", None);
    assert_eq!(st, 200);
    assert!(
        status2.contains(&hub_id),
        "hub_id should be stable: {status2}"
    );

    let (st, reg) = http(
        port,
        "POST",
        "/api/v1/bench/runs",
        Some(r#"{"title":"smoke","command":"test"}"#),
    );
    assert_eq!(st, 200, "{reg}");
    assert!(reg.contains(&hub_id), "{reg}");
    let run_id = json_str(&reg, "run_id");
    let out_dir = json_str(&reg, "out_dir");

    let (st, list) = http(port, "GET", "/api/v1/bench/runs", None);
    assert_eq!(st, 200, "{list}");
    assert!(list.contains(&run_id), "{list}");

    std::fs::write(
        PathBuf::from(&out_dir).join("progress.json"),
        r#"{"state":"running","completed":2,"total":5,"variant":"quick"}"#,
    )
    .unwrap();

    let (st, detail) = http(port, "GET", &format!("/api/v1/bench/runs/{run_id}"), None);
    assert_eq!(st, 200, "{detail}");
    assert!(
        detail.contains("running") || detail.contains("\"completed\""),
        "{detail}"
    );
    assert!(
        detail.contains("\"completed\":2") || detail.contains("\"completed\": 2"),
        "{detail}"
    );

    std::fs::write(
        PathBuf::from(&out_dir).join("status-final.json"),
        r#"{"state":"complete"}"#,
    )
    .unwrap();
    let (st, detail) = http(port, "GET", &format!("/api/v1/bench/runs/{run_id}"), None);
    assert_eq!(st, 200, "{detail}");
    assert!(detail.contains("complete"), "{detail}");

    let log_line = format!(
        r#"{{"time":"2026-01-01T00:00:00Z","severity":"INFO","body":"bench log","service":"smoke","airbug.run_id":"{run_id}"}}"#
    );
    std::fs::write(
        root.join("dash/collector/data/logs.json"),
        format!("{log_line}\n"),
    )
    .unwrap();

    let (st, logs) = http(
        port,
        "GET",
        &format!("/api/v1/logs?limit=20&run_id={run_id}"),
        None,
    );
    assert_eq!(st, 200, "{logs}");
    assert!(logs.contains("bench log"), "{logs}");

    let (st, logs_other) = http(
        port,
        "GET",
        "/api/v1/logs?limit=20&run_id=00000000-0000-0000-0000-000000000000",
        None,
    );
    assert_eq!(st, 200, "{logs_other}");
    assert!(!logs_other.contains("bench log"), "{logs_other}");

    let event = format!(
        r#"{{
      "schema_version": 1,
      "event_id": "run-err-1",
      "timestamp": "2026-01-01T00:00:00.000Z",
      "level": "error",
      "message": "run correlated boom",
      "fingerprint": ["run:fp"],
      "breadcrumbs": [],
      "tags": {{"airbug.run_id": "{run_id}"}},
      "extra": {{}},
      "contexts": {{}}
    }}"#
    );
    let (st, body) = http(port, "POST", "/api/v1/errors", Some(&event));
    assert_eq!(st, 200, "{body}");

    let (st, issues) = http(
        port,
        "GET",
        &format!("/api/v1/issues?run_id={run_id}"),
        None,
    );
    assert_eq!(st, 200, "{issues}");
    assert!(
        issues.contains("run correlated boom") || issues.contains("ISSUE-"),
        "{issues}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn serve_unit_report_route_and_traversal_guard() {
    let root: PathBuf =
        std::env::temp_dir().join(format!("airbug-hub-report-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("dash/hub/data")).unwrap();
    std::fs::create_dir_all(root.join("target/airbug-report")).unwrap();
    std::fs::write(
        root.join("target/airbug-report/index.html"),
        "<html><body>airbug report</body></html>",
    )
    .unwrap();

    let (port, _hub) = start_hub(&root);

    let (st, body) = http(port, "GET", "/api/v1/status", None);
    assert_eq!(st, 200, "{body}");
    let status: serde_json::Value = serde_json::from_str(&body).expect("status JSON");
    let report_api = status["apis"]
        .as_array()
        .and_then(|apis| {
            apis.iter()
                .find(|api| api["href"] == format!("http://127.0.0.1:{port}/report/index.html"))
        })
        .expect("unit report endpoint in status");
    assert_eq!(report_api["method"], "GET");
    assert_eq!(report_api["available"], true);

    let (st, body) = http(port, "GET", "/report/index.html", None);
    assert_eq!(st, 200, "{body}");
    assert!(body.contains("airbug report"), "{body}");

    let (st, body) = http(port, "GET", "/report/../secret", None);
    assert_eq!(st, 404, "{body}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn serve_unified_event_archive_accepts_trace() {
    let root: PathBuf =
        std::env::temp_dir().join(format!("airbug-hub-events-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("dash/hub/data")).unwrap();

    let (port, _hub) = start_hub(&root);

    let event = r#"{
      "model_version": 1,
      "event_id": "trace-1",
      "timestamp": "2026-01-01T00:00:00Z",
      "service": "checkout",
      "environment": "test",
      "release": null,
      "trace_id": "abc",
      "span_id": "def",
      "tags": {},
      "payload": {
        "signal": "trace",
        "data": {
          "trace_id": "abc",
          "span_id": "def",
          "parent_span_id": null,
          "name": "checkout",
          "attributes": {"http.method": "GET"}
        }
      }
    }"#;
    let (st, body) = http(port, "POST", "/api/v1/events", Some(event));
    assert_eq!(st, 202, "{body}");
    assert!(body.contains("\"trace\""), "{body}");

    for (query, count) in [
        ("service=checkout&environment=test&signal=trace", 1),
        ("service=other", 0),
        ("signal=error", 0),
        ("tag_missing=value", 0),
    ] {
        let (status, body) = http(port, "GET", &format!("/api/v1/events?{query}"), None);
        assert_eq!(status, 200, "{body}");
        let result: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(result["count"], count, "{query}: {body}");
        assert_eq!(result["items"].as_array().unwrap().len(), count as usize);
    }
    let (status, body) = http(port, "GET", "/api/v1/events?offset=1&limit=1", None);
    assert_eq!(status, 200, "{body}");
    let result: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(result["count"], 1);
    assert!(result["items"].as_array().unwrap().is_empty());

    let archived = std::fs::read_to_string(root.join("dash/hub/data/events.jsonl")).unwrap();
    assert!(archived.contains("\"event_id\":\"trace-1\""), "{archived}");
    assert!(archived.contains("\"signal\":\"trace\""), "{archived}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn launch_history_updates_and_serves_only_registered_attachments() {
    let root = std::env::temp_dir().join(format!("airbug-launch-history-{}", std::process::id()));
    let run = root.join("target/airbug-report/runs/123-456");
    std::fs::create_dir_all(run.join("0")).unwrap();
    let (port, hub) = start_hub(&root);
    let report = serde_json::json!({"version":1,"id":"123-456","kind":"test","state":"running","tests":[{"name":"example","status":"running"}]});
    std::fs::write(run.join("run.json"), report.to_string()).unwrap();
    let (status, body) = http(port, "GET", "/api/v1/launches", None);
    assert_eq!(status, 200);
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["runs"][0]["counts"]["running"], 1);
    assert!(value["runs"][0].get("tests").is_none());
    let (status, body) = http(port, "GET", "/api/v1/runs?kind=test", None);
    assert_eq!(status, 200);
    let timeline: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(timeline["runs"][0]["href"], "#/run/123-456");
    assert_eq!(timeline["runs"][0]["totals"]["total"], 1);
    assert_eq!(timeline["live"], 0); // Missing timestamps make this fixture stale.
    let (_, body) = http(port, "GET", "/api/v1/runs?kind=bench", None);
    assert!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap()["runs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    std::fs::write(run.join("0/events.jsonl"), "{\"type\":\"attachment\",\"file\":\"attachment-1-1.bin\",\"name\":\"payload\"}\n{unfinished").unwrap();
    std::fs::write(run.join("0/attachment-1-1.bin"), "payload").unwrap();
    std::fs::write(run.join("0/attachment-1-2.bin"), "unlisted").unwrap();
    let (status, body) = http(port, "GET", "/api/v1/launches/123-456/cases/0", None);
    assert_eq!(status, 200);
    let value: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["events"].as_array().unwrap().len(), 1);
    assert_eq!(value["warnings"].as_array().unwrap().len(), 1);
    let (status, body) = http(
        port,
        "GET",
        "/api/v1/launches/123-456/cases/0/attachments/attachment-1-1.bin",
        None,
    );
    assert_eq!((status, body.as_str()), (200, "payload"));
    for path in [
        "/api/v1/launches/../Cargo.toml",
        "/api/v1/launches/123-456/cases/99",
        "/api/v1/launches/123-456/cases/0/attachments/attachment-1-2.bin",
    ] {
        assert_eq!(http(port, "GET", path, None).0, 404);
    }
    let finished = report.to_string().replace("running", "passed");
    std::fs::write(run.join("run.json"), finished).unwrap();
    let (_, body) = http(port, "GET", "/api/v1/launches/123-456", None);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap()["state"],
        "passed"
    );
    let (status, body) = http(port, "GET", "/api/v1/runs/123-456", None);
    assert_eq!(status, 200, "{body}");
    let adapted: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(adapted["report"]["tests"][0]["name"], "example");
    assert_eq!(adapted["report"]["tests"][0]["status"], "passed");
    assert_eq!(adapted["report"]["suites"][0]["totals"]["passed"], 1);
    assert_eq!(
        adapted["report"]["tests"][0]["attachments"][0]["href"],
        "/api/v1/launches/123-456/cases/0/attachments/attachment-1-1.bin"
    );
    assert_eq!(
        adapted["report"]["diagnostics"].as_array().unwrap().len(),
        1
    );
    assert_eq!(adapted["rerun"]["supported"], false);
    let (_, body) = http(port, "GET", "/api/v1/runs/latest?lite=1", None);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap()["run_id"],
        "123-456"
    );
    let bench = root.join("target/airbug-report/runs/123-457");
    std::fs::create_dir_all(&bench).unwrap();
    let fixture = serde_json::json!({"version":1,"id":"123-457","kind":"bench","title":"direct cargo bench","state":"passed",
        "tests":[{"suite":"demo","name":"sum","status":"passed","duration":0.2,"ns_per_op":42.5}]});
    std::fs::write(bench.join("run.json"), fixture.to_string()).unwrap();
    let (_, body) = http(port, "GET", "/api/v1/runs?kind=bench", None);
    let timeline: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(timeline["runs"][0]["href"], "#/run/123-457");
    let (status, body) = http(port, "GET", "/api/v1/runs/123-457", None);
    assert_eq!(status, 200, "{body}");
    let adapted: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(adapted["report"]["kind"], "bench");
    assert_eq!(adapted["report"]["tests"][0]["ns_per_op"], 42.5);
    assert_eq!(adapted["report"]["tests"][0]["duration_s"], 0.2);
    let (_, html) = http(port, "GET", "/", None);
    assert!(!html.contains("panel-launches"));
    assert!(!html.contains("/static/runs.js"));
    drop(hub);
    std::fs::remove_dir_all(root).unwrap();
}

/// A throwaway crate with every outcome libtest can report, plus `airbug_test::report` steps.
/// `POST /runs/<id>/rerun` starts a runner for just the failed test, linked to the original.
fn rerun_failed_tests(port: u16, run_id: &str) {
    let path = format!("/api/v1/runs/{run_id}/rerun");
    let (st, body) = http(port, "POST", &path, None);
    assert_eq!(st, 403, "only JSON posts may start processes: {body}");
    let (st, body) = http(port, "POST", "/api/v1/runs/latest/rerun", Some("{"));
    assert_eq!(st, 400, "{body}");
    let (st, body) = http(port, "POST", &path, Some(r#"{"failed":true}"#));
    assert_eq!(st, 202, "{body}");
    let started: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(started["rerun_of"], run_id, "{body}");
    assert_eq!(started["tests"], 1, "{body}");
    let rerun_id = started["run_id"].as_str().unwrap().to_string();

    let deadline = Instant::now() + Duration::from_secs(300);
    let detail = loop {
        let (st, body) = http(port, "GET", &format!("/api/v1/runs/{rerun_id}"), None);
        if st == 200 {
            let detail: serde_json::Value = serde_json::from_str(&body).unwrap();
            let state = detail["item"]["state"].as_str().unwrap_or("").to_string();
            if !matches!(state.as_str(), "building" | "running") {
                break detail;
            }
        }
        assert!(
            Instant::now() < deadline,
            "rerun did not finish: {st} {body}"
        );
        thread::sleep(Duration::from_millis(300));
    };
    assert_eq!(detail["item"]["state"], "failed", "{detail}");
    assert_eq!(detail["manifest"]["rerun_of"], run_id, "{detail}");
    assert!(
        detail["manifest"]["title"]
            .as_str()
            .unwrap()
            .ends_with("rerun failed"),
        "{detail}"
    );
    let tests = detail["report"]["tests"].as_array().unwrap();
    assert_eq!(tests.len(), 1, "{detail}");
    assert_eq!(tests[0]["name"], "tests::fails", "{detail}");
    assert_eq!(tests[0]["status"], "failed", "{detail}");
    eprintln!(
        "rerun e2e: {} → {rerun_id}: {}",
        run_id, detail["manifest"]["title"]
    );
}

fn write_fixture(root: &Path) {
    let unit = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../unit");
    std::fs::create_dir_all(root.join("src")).unwrap();
    // Start from the workspace lockfile so the fixture resolves the same versions offline-ish.
    let _ = std::fs::copy(unit.join("../Cargo.lock"), root.join("Cargo.lock"));
    std::fs::write(
        root.join("Cargo.toml"),
        format!(
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
             [dev-dependencies]\nairbug-test = {{ path = '{}' }}\n\n[workspace]\n",
            unit.display()
        ),
    )
    .unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        r#"
/// ```
/// assert_eq!(demo::add(2, 2), 4);
/// ```
pub fn add(a: i32, b: i32) -> i32 {
    a + b
}

#[cfg(test)]
mod tests {
    #[test]
    fn adds() {
        assert_eq!(super::add(2, 2), 4);
    }

    #[test]
    fn fails() {
        assert_eq!(super::add(2, 2), 5, "math is broken");
    }

    #[test]
    #[ignore = "slow"]
    fn skipped() {}

    #[test]
    #[should_panic]
    fn panics() {
        panic!("expected");
    }

    #[test]
    fn reported() {
        airbug_test::report::step("Outer", || {
            airbug_test::report::step("Inner", || {
                airbug_test::report::assert_equal("sum", &4, &super::add(2, 2));
            });
        });
    }
}
"#,
    )
    .unwrap();
}

#[test]
fn test_runner_writes_a_live_run_the_hub_serves() {
    let root: PathBuf =
        std::env::temp_dir().join(format!("airbug-hub-testrun-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write_fixture(&root);

    // Nobody listens on this port, so the runner must not wait for a hub.
    let output = Command::new(cli_bin())
        .args([
            "test",
            "--root",
            root.to_str().unwrap(),
            "--port",
            &free_port().to_string(),
            "--quiet",
        ])
        .output()
        .expect("run cargo-airbug test");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(101), "{stderr}");
    assert!(
        stderr.contains("failed — 4 passed, 1 failed, 1 ignored"),
        "{stderr}"
    );
    assert!(
        stderr.contains("FAILED demo (src/lib.rs) › tests::fails"),
        "{stderr}"
    );

    let (port, _hub) = start_hub(&root);
    let (st, body) = http(port, "GET", "/api/v1/runs?kind=test", None);
    assert_eq!(st, 200, "{body}");
    let runs: serde_json::Value = serde_json::from_str(&body).unwrap();
    let run = &runs["runs"][0];
    assert_eq!(run["kind"], "test", "{body}");
    assert_eq!(run["state"], "failed", "{body}");
    assert_eq!(run["totals"]["total"], 6, "{body}");
    let run_id = run["run_id"].as_str().unwrap().to_string();

    let (st, body) = http(port, "GET", "/api/v1/runs/latest", None);
    assert_eq!(st, 200, "{body}");
    let detail: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(detail["run_id"], run_id.as_str());
    let tests = detail["report"]["tests"].as_array().unwrap();
    let find = |name: &str| {
        tests
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("{name} missing in {body}"))
    };
    assert_eq!(find("tests::adds")["status"], "passed");
    assert_eq!(find("tests::panics")["status"], "passed");
    assert_eq!(find("tests::skipped")["status"], "ignored");
    assert_eq!(find("tests::skipped")["ignore_reason"], "slow");
    let failed = find("tests::fails");
    assert_eq!(failed["status"], "failed");
    assert!(
        failed["output"]
            .as_str()
            .unwrap()
            .contains("math is broken"),
        "{body}"
    );
    // rustdoc names doctests after the file path, which uses `\` on Windows.
    let doctest = tests
        .iter()
        .find(|t| {
            t["name"]
                .as_str()
                .unwrap_or("")
                .ends_with(" - add (line 2)")
        })
        .unwrap_or_else(|| panic!("doctest missing in {body}"));
    assert_eq!(doctest["status"], "passed", "{body}");
    let reported = find("tests::reported");
    assert_eq!(reported["steps"][0]["name"], "Outer", "{body}");
    assert_eq!(
        reported["steps"][0]["children"][0]["name"], "Inner",
        "{body}"
    );
    assert_eq!(
        reported["steps"][0]["children"][0]["comparisons"][0]["name"], "sum",
        "{body}"
    );

    assert_eq!(detail["rerun"]["supported"], true, "{body}");
    assert_eq!(detail["rerun"]["failed"], 1, "{body}");
    assert!(
        detail["rerun"]["command_failed"]
            .as_str()
            .unwrap()
            .contains("--exact tests::fails"),
        "{body}"
    );

    let (st, body) = http(port, "GET", &format!("/runs/{run_id}/index.html"), None);
    assert_eq!(st, 200);
    assert!(body.contains("AirbugTestRun"), "standalone report");
    let (st, _) = http(
        port,
        "GET",
        &format!("/runs/{run_id}/../manifest.json"),
        None,
    );
    assert_eq!(st, 404);
    let (st, body) = http(port, "GET", "/static/testrun.js", None);
    assert_eq!(st, 200);
    assert!(body.contains("AirbugTestRun"));

    rerun_failed_tests(port, &run_id);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn nextest_runner_reports_the_same_fixture() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let installed = Command::new(&cargo)
        .args(["nextest", "--version"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !installed {
        eprintln!("skipping: cargo-nextest is not installed");
        return;
    }
    let root: PathBuf =
        std::env::temp_dir().join(format!("airbug-hub-nextest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write_fixture(&root);

    let output = Command::new(cli_bin())
        .args([
            "test",
            "--nextest",
            "--root",
            root.to_str().unwrap(),
            "--port",
            &free_port().to_string(),
            "--quiet",
        ])
        .output()
        .expect("run cargo-airbug test --nextest");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_ne!(output.status.code(), Some(0), "{stderr}");
    assert!(
        stderr.contains("failed — 3 passed, 1 failed, 1 ignored"),
        "{stderr}"
    );

    let (port, _hub) = start_hub(&root);
    let (st, body) = http(port, "GET", "/api/v1/runs/latest", None);
    assert_eq!(st, 200, "{body}");
    let detail: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(detail["manifest"]["runner"], "nextest", "{body}");
    assert_eq!(detail["item"]["state"], "failed", "{body}");
    let tests = detail["report"]["tests"].as_array().unwrap();
    let find = |name: &str| {
        tests
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("{name} missing in {body}"))
    };
    assert_eq!(find("tests::adds")["status"], "passed");
    assert_eq!(find("tests::adds")["suite"], "demo", "{body}");
    assert_eq!(find("tests::panics")["status"], "passed");
    assert_eq!(find("tests::skipped")["status"], "ignored");
    let failed = find("tests::fails");
    assert_eq!(failed["status"], "failed");
    assert!(
        failed["output"]
            .as_str()
            .unwrap_or("")
            .contains("math is broken"),
        "{body}"
    );
    let reported = find("tests::reported");
    assert_eq!(reported["status"], "passed");
    assert_eq!(reported["steps"][0]["name"], "Outer", "{body}");

    assert_eq!(detail["rerun"]["nextest"], true, "{body}");
    let command = detail["rerun"]["command_failed"].as_str().unwrap();
    assert!(command.contains("--nextest"), "{command}");
    assert!(command.contains("test(=tests::fails)"), "{command}");
    eprintln!(
        "nextest e2e: {} tests, rerun command: {command}",
        tests.len()
    );

    let _ = std::fs::remove_dir_all(&root);
}

fn http_bytes(
    port: u16,
    method: &str,
    path: &str,
    content_type: &str,
    encoding: Option<&str>,
    body: &[u8],
) -> (u16, Vec<u8>) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(enc) = encoding {
        req.push_str(&format!("Content-Encoding: {enc}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    stream.write_all(body).unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).unwrap();
    let sep = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&buf[..sep]);
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, buf[sep + 4..].to_vec())
}

fn start_hub_with_builtin_collector(root: &Path) -> (u16, u16, u16, HubProc) {
    let marker = root.file_name().unwrap().to_string_lossy().into_owned();
    for _ in 0..10 {
        let port = free_port();
        let c_http = free_port();
        let c_grpc = free_port();
        if port == c_http || port == c_grpc || c_http == c_grpc {
            continue;
        }
        let child = hub_bin()
            // Reruns start the CLI; outside tests the CLI sets this when it starts the hub.
            .env("AIRBUG_CLI", cli_bin())
            .args([
                "serve",
                "--root",
                root.to_str().unwrap(),
                "--port",
                &port.to_string(),
                "--collector-mode",
                "builtin",
                "--collector-http-port",
                &c_http.to_string(),
                "--collector-grpc-port",
                &c_grpc.to_string(),
            ])
            .spawn()
            .expect("spawn hub with builtin collector");
        let mut hub = HubProc(child);
        if serves_root(&mut hub, port, &marker) {
            return (port, c_http, c_grpc, hub);
        }
    }
    panic!("no hub with builtin collector serves {marker}");
}

#[test]
fn serve_native_otlp_collector_traces_metrics_logs_profiles_and_issue_correlation() {
    use flate2::{Compression, write::GzEncoder};
    use opentelemetry_proto::tonic::{
        collector::trace::v1::{
            ExportTraceServiceRequest, trace_service_client::TraceServiceClient,
        },
        common::v1::{AnyValue, KeyValue, any_value::Value as ProtoAny},
        resource::v1::Resource,
        trace::v1::{ResourceSpans, ScopeSpans, Span, Status as SpanStatus, span::Event as SpanEv},
    };
    use prost::Message as _;

    let root: PathBuf =
        std::env::temp_dir().join(format!("airbug-hub-otlp-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("dash/hub/data")).unwrap();

    let (port, c_http, c_grpc, _hub) = start_hub_with_builtin_collector(&root);

    let trace_hex = "5b8efff798038103d269b633813fc60c";
    let root_span_hex = "1111111111111111";
    let child_span_hex = "2222222222222222";
    let trace_bytes = hex::decode(trace_hex).unwrap();
    let root_span_bytes = hex::decode(root_span_hex).unwrap();
    let child_span_bytes = hex::decode(child_span_hex).unwrap();

    // 1. Ingest parent span on `gateway` over HTTP Protobuf + gzip to Hub `:port/v1/traces`
    let root_req = ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: Some(Resource {
                attributes: vec![KeyValue {
                    key: "service.name".into(),
                    value: Some(AnyValue {
                        value: Some(ProtoAny::StringValue("gateway".into())),
                    }),
                }],
                dropped_attributes_count: 0,
                entity_refs: vec![],
            }),
            scope_spans: vec![ScopeSpans {
                scope: None,
                spans: vec![Span {
                    trace_id: trace_bytes.clone(),
                    span_id: root_span_bytes.clone(),
                    parent_span_id: vec![],
                    trace_state: String::new(),
                    flags: 1,
                    name: "POST /checkout".into(),
                    kind: 2, // SERVER
                    start_time_unix_nano: 1_700_000_000_000_000_000,
                    end_time_unix_nano: 1_700_000_000_080_000_000, // 80ms
                    attributes: vec![],
                    dropped_attributes_count: 0,
                    events: vec![],
                    dropped_events_count: 0,
                    links: vec![],
                    dropped_links_count: 0,
                    status: Some(SpanStatus {
                        message: String::new(),
                        code: 1,
                    }),
                }],
                schema_url: String::new(),
            }],
            schema_url: String::new(),
        }],
    };
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&root_req.encode_to_vec()).unwrap();
    let gz_bytes = gz.finish().unwrap();
    let (st, _) = http_bytes(
        port,
        "POST",
        "/v1/traces",
        "application/x-protobuf",
        Some("gzip"),
        &gz_bytes,
    );
    assert_eq!(st, 200);

    // 2. Ingest child error span on `billing` over Tonic gRPC (`:c_grpc`)
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut client = TraceServiceClient::connect(format!("http://127.0.0.1:{c_grpc}"))
            .await
            .unwrap()
            .send_compressed(tonic::codec::CompressionEncoding::Gzip);
        client
            .export(ExportTraceServiceRequest {
                resource_spans: vec![ResourceSpans {
                    resource: Some(Resource {
                        attributes: vec![KeyValue {
                            key: "service.name".into(),
                            value: Some(AnyValue {
                                value: Some(ProtoAny::StringValue("billing".into())),
                            }),
                        }],
                        dropped_attributes_count: 0,
                        entity_refs: vec![],
                    }),
                    scope_spans: vec![ScopeSpans {
                        scope: None,
                        spans: vec![Span {
                            trace_id: trace_bytes.clone(),
                            span_id: child_span_bytes.clone(),
                            parent_span_id: root_span_bytes.clone(),
                            trace_state: String::new(),
                            flags: 1,
                            name: "charge_card".into(),
                            kind: 3, // CLIENT
                            start_time_unix_nano: 1_700_000_000_010_000_000,
                            end_time_unix_nano: 1_700_000_000_070_000_000, // 60ms
                            attributes: vec![],
                            dropped_attributes_count: 0,
                            events: vec![SpanEv {
                                time_unix_nano: 1_700_000_000_065_000_000,
                                name: "exception".into(),
                                attributes: vec![KeyValue {
                                    key: "exception.message".into(),
                                    value: Some(AnyValue {
                                        value: Some(ProtoAny::StringValue("card declined".into())),
                                    }),
                                }],
                                dropped_attributes_count: 0,
                            }],
                            dropped_events_count: 0,
                            links: vec![],
                            dropped_links_count: 0,
                            status: Some(SpanStatus {
                                message: "declined".into(),
                                code: 2, // ERROR
                            }),
                        }],
                        schema_url: String::new(),
                    }],
                    schema_url: String::new(),
                }],
            })
            .await
            .unwrap();
    });

    // 3. Ingest OTLP Histogram + Exemplar via builtin HTTP collector `:c_http/v1/metrics`
    let metrics_payload = serde_json::json!({
        "resourceMetrics": [{
            "resource": {"attributes": [{"key": "service.name", "value": {"stringValue": "gateway"}}]},
            "scopeMetrics": [{
                "metrics": [{
                    "name": "http.server.duration",
                    "unit": "ms",
                    "histogram": {
                        "aggregationTemporality": 2,
                        "dataPoints": [{
                            "timeUnixNano": "1700000000080000000",
                            "count": "10",
                            "sum": 420.0,
                            "min": 5.0,
                            "max": 95.0,
                            "explicitBounds": [10.0, 50.0, 100.0],
                            "bucketCounts": ["2", "5", "3", "0"],
                            "exemplars": [{
                                "timeUnixNano": "1700000000070000000",
                                "asDouble": 80.0,
                                "traceId": trace_hex,
                                "spanId": root_span_hex
                            }]
                        }]
                    }
                }]
            }]
        }]
    })
    .to_string();
    let (st, _) = http_bytes(
        c_http,
        "POST",
        "/v1/metrics",
        "application/json",
        None,
        metrics_payload.as_bytes(),
    );
    assert_eq!(st, 200);

    // 4. Ingest correlated OTLP Log via `:c_http/v1/logs`
    let logs_payload = serde_json::json!({
        "resourceLogs": [{
            "resource": {"attributes": [{"key": "service.name", "value": {"stringValue": "billing"}}]},
            "scopeLogs": [{
                "logRecords": [{
                    "timeUnixNano": "1700000000065000000",
                    "severityText": "ERROR",
                    "body": {"stringValue": "stripe charge declined"},
                    "traceId": trace_hex,
                    "spanId": child_span_hex
                }]
            }]
        }]
    })
    .to_string();
    let (st, _) = http_bytes(
        c_http,
        "POST",
        "/v1/logs",
        "application/json",
        None,
        logs_payload.as_bytes(),
    );
    assert_eq!(st, 200);

    // 5. Ingest OTLP Profile (`v1development`) linked to `trace_hex` via `:port/v1development/profiles`
    let profiles_payload = serde_json::json!({
        "stringTable": ["", "cpu", "nanoseconds", "checkout_handler", "charge_card", "src/billing.rs"],
        "functionTable": [
            {"nameStrindex": 3, "filenameStrindex": 5, "startLine": 10},
            {"nameStrindex": 4, "filenameStrindex": 5, "startLine": 42}
        ],
        "locationTable": [
            {"line": [{"functionIndex": 0, "line": 14}]},
            {"line": [{"functionIndex": 1, "line": 48}]}
        ],
        "linkTable": [
            {"traceId": trace_hex, "spanId": child_span_hex}
        ],
        "resourceProfiles": [{
            "resource": {"attributes": [{"key": "service.name", "value": {"stringValue": "billing"}}]},
            "scopeProfiles": [{
                "profiles": [{
                    "sampleType": [{"typeStrindex": 1, "unitStrindex": 2}],
                    "locationIndices": [0, 1],
                    "sample": [{
                        "locationsStartIndex": 0,
                        "locationsLength": 2,
                        "value": [125000],
                        "linkIndex": 0
                    }]
                }]
            }]
        }]
    })
    .to_string();
    let (st, _) = http_bytes(
        port,
        "POST",
        "/v1development/profiles",
        "application/json",
        None,
        profiles_payload.as_bytes(),
    );
    assert_eq!(st, 200);

    // 6. Post correlated airbug-err Event to `/api/v1/errors`
    let err_event = serde_json::json!({
        "schema_version": 1,
        "event_id": "err-corr-1",
        "timestamp": "2026-01-01T00:00:00.000Z",
        "level": "error",
        "service": "billing",
        "message": "card declined in checkout",
        "fingerprint": ["billing:declined"],
        "trace_id": trace_hex,
        "span_id": child_span_hex
    })
    .to_string();
    let (st, err_resp) = http(port, "POST", "/api/v1/errors", Some(&err_event));
    assert_eq!(st, 200, "{err_resp}");

    // 7. Verify `/api/v1/traces` (list + Service Topology edge gateway -> billing + RED)
    let (st, tr_list_body) = http(port, "GET", "/api/v1/traces", None);
    assert_eq!(st, 200, "{tr_list_body}");
    let tr_list: serde_json::Value = serde_json::from_str(&tr_list_body).unwrap();
    assert_eq!(tr_list["traces"].as_array().unwrap().len(), 1);
    assert_eq!(tr_list["traces"][0]["status"], "ERROR");
    assert_eq!(tr_list["topology"]["edges"][0]["caller"], "gateway");
    assert_eq!(tr_list["topology"]["edges"][0]["callee"], "billing");
    assert!(!tr_list["red"].as_array().unwrap().is_empty());

    // 8. Verify `/api/v1/traces/:trace_id` joins waterfall + correlated logs + correlated issues!
    let (st, tr_detail_body) = http(port, "GET", &format!("/api/v1/traces/{trace_hex}"), None);
    assert_eq!(st, 200, "{tr_detail_body}");
    let tr_detail: serde_json::Value = serde_json::from_str(&tr_detail_body).unwrap();
    assert_eq!(tr_detail["trace"]["span_count"], 2);
    assert!(tr_detail["trace"]["critical_path_ms"].as_f64().unwrap() >= 60.0);
    assert_eq!(tr_detail["logs"].as_array().unwrap().len(), 1);
    assert_eq!(tr_detail["logs"][0]["body"], "stripe charge declined");
    assert_eq!(tr_detail["issues"].as_array().unwrap().len(), 1);
    assert!(
        tr_detail["issues"][0]["title"]
            .as_str()
            .unwrap()
            .contains("card declined")
    );

    // 9. Verify `/api/v1/zpages/tracez`
    let (st, tz_body) = http(port, "GET", "/api/v1/zpages/tracez", None);
    assert_eq!(st, 200, "{tz_body}");
    let tz: serde_json::Value = serde_json::from_str(&tz_body).unwrap();
    assert_eq!(tz["operations"].as_array().unwrap().len(), 2);

    // 10. Verify `/api/v1/metrics` percentiles + exemplars
    let (st, m_body) = http(port, "GET", "/api/v1/metrics", None);
    assert_eq!(st, 200, "{m_body}");
    let m: serde_json::Value = serde_json::from_str(&m_body).unwrap();
    assert_eq!(m["percentiles"].as_array().unwrap().len(), 1);
    assert!(m["percentiles"][0]["p95"].as_f64().unwrap() > 50.0);
    assert_eq!(m["exemplars"][0]["trace_id"], trace_hex);

    // 11. Verify `/api/v1/profiles?trace_id=...`
    let (st, p_body) = http(
        port,
        "GET",
        &format!("/api/v1/profiles?trace_id={trace_hex}"),
        None,
    );
    assert_eq!(st, 200, "{p_body}");
    let p: serde_json::Value = serde_json::from_str(&p_body).unwrap();
    assert_eq!(p["total_value"], 125000);
    assert_eq!(p["flamechart"]["children"][0]["name"], "checkout_handler");

    // 12. Static frontend modules for Traces and Profiles are served
    assert_eq!(
        http(port, "GET", "/static/js/sections/traces.js", None).0,
        200
    );
    assert_eq!(
        http(port, "GET", "/static/js/sections/profiles.js", None).0,
        200
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// The run page asks one endpoint about any run: an announced matrix is described with its
/// cells, its logs and where its files are served — also outside `.airbug-bench`.
#[test]
fn run_page_describes_an_announced_matrix() {
    let root = std::env::temp_dir().join(format!("airbug-hub-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let out = root.join("elsewhere/grid");
    for (cell, done) in [("0", 3), ("1", 1)] {
        let dir = out.join(cell);
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::write(dir.join("logs/0-candidate.stdout"), "hello\n").unwrap();
        std::fs::write(
            dir.join("progress.json"),
            format!(r#"{{"completed":{done},"total":3,"variant":"candidate"}}"#),
        )
        .unwrap();
    }
    std::fs::write(out.join("0/status-final.json"), r#"{"state":"complete"}"#).unwrap();
    std::fs::write(out.join("0/run.json"), "{}").unwrap();
    std::fs::write(out.join("matrix.json"), r#"[{"--cpu":"1"},{"--cpu":"2"}]"#).unwrap();
    let store = root.join(".airbug/runs/bench-7-7");
    std::fs::create_dir_all(&store).unwrap();
    let manifest = serde_json::json!({
        "schema": "airbug.run/1", "kind": "bench", "run_id": "bench-7-7", "title": "grid",
        "started_at_ms": 1000, "artifacts": out.display().to_string(),
    });
    std::fs::write(store.join("manifest.json"), manifest.to_string()).unwrap();
    std::fs::write(
        store.join("progress.json"),
        r#"{"run_id":"bench-7-7","kind":"bench","state":"running"}"#,
    )
    .unwrap();

    let (port, _hub) = start_hub(&root);
    let (status, body) = http(port, "GET", "/api/v1/run?id=bench-7-7", None);
    assert_eq!(status, 200, "{body}");
    let run: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(run["kind"], "bench");
    assert_eq!(run["state"], "running", "one cell is still going: {run}");
    assert_eq!(run["progress"]["completed"], 4);
    assert_eq!(run["progress"]["total"], 6);
    assert_eq!(run["progress"]["variant"], "--cpu 2 · candidate");
    assert_eq!(run["matrix"], true);
    assert_eq!(run["cells"][1]["axes"]["--cpu"], "2");
    assert_eq!(run["cells"][0]["state"], "complete");
    assert_eq!(run["files"], "/runs/bench-7-7/files/");
    assert_eq!(run["logs"][0]["path"], "0/logs/0-candidate.stdout");

    let (status, body) = http(
        port,
        "GET",
        "/runs/bench-7-7/files/0/logs/0-candidate.stdout",
        None,
    );
    assert_eq!((status, body.as_str()), (200, "hello\n"));
    let (status, _) = http(port, "GET", "/runs/bench-7-7/files/../manifest.json", None);
    assert_eq!(status, 404);
    let (status, _) = http(port, "GET", "/api/v1/run?id=nope", None);
    assert_eq!(status, 404);
    let (_, body) = http(port, "GET", "/api/v1/runs?kind=bench", None);
    let timeline: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(timeline["runs"][0]["href"], "#/run/bench-7-7");
    let _ = std::fs::remove_dir_all(&root);
}
