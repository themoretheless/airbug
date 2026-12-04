use airbug_bench::{
    model::{hash_file, write_new},
    *,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Program {
    pub path: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub cwd: Option<PathBuf>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    #[serde(default)]
    pub privacy: Option<crate::privacy::Policy>,
    /// Additional variants compared against baseline in a balanced crossover.
    #[serde(default)]
    pub variants: BTreeMap<String, Program>,
    #[serde(default)]
    pub start_pair: u32,
    pub candidate: Program,
    pub baseline: Option<Program>,
    #[serde(default = "repeats")]
    pub repetitions: u32,
    #[serde(default = "timeout")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub protocol: bool,
    #[serde(default)]
    pub fixtures: Vec<PathBuf>,
    #[serde(default)]
    pub contract: BTreeMap<String, String>,
    #[serde(default)]
    pub provenance: BTreeMap<String, String>,
}
fn repeats() -> u32 {
    12
}
fn timeout() -> u64 {
    60_000
}
#[derive(Clone, Debug, Serialize)]
struct Entry {
    process: u32,
    pair: Option<u32>,
    variant: String,
}
static CANCELLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(unix)]
extern "C" fn cancel(_: libc::c_int) {
    CANCELLED.store(true, std::sync::atomic::Ordering::Relaxed);
}
fn progress(out: &Path, completed: usize, total: usize, variant: &str) -> Result<()> {
    let temp = out.join("progress.next.json");
    fs::write(
        &temp,
        serde_json::to_vec(
            &serde_json::json!({"state":"running","completed":completed,"total":total,"variant":variant}),
        )?,
    )?;
    fs::rename(temp, out.join("progress.json"))?;
    Ok(())
}
pub fn install_cancel_handler() {
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGINT, cancel as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, cancel as *const () as libc::sighandler_t);
    }
}
pub(crate) struct Lease(#[allow(dead_code)] File);
struct ChildGuard {
    child: std::process::Child,
    reaped: bool,
    #[cfg(unix)]
    group_signaled: bool,
}
impl ChildGuard {
    fn new(child: std::process::Child) -> Self {
        Self {
            child,
            reaped: false,
            #[cfg(unix)]
            group_signaled: false,
        }
    }
    #[cfg(unix)]
    fn signal_group_once(&mut self) {
        if !self.group_signaled {
            // SAFETY: Called only while `self.child` has not yet been reaped by `waitpid`,
            // so `self.child.id()` still refers to this process group leader.
            unsafe {
                libc::kill(-(self.child.id() as i32), libc::SIGKILL);
            }
            self.group_signaled = true;
        }
    }
    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        if self.reaped {
            return Ok(None);
        }
        #[cfg(unix)]
        {
            if !self.group_signaled {
                // SAFETY: `waitid` with `WNOWAIT | WNOHANG` peeks exit state without reaping the
                // child, keeping the PID reserved until `self.child.try_wait()` reaps it below.
                // If the child has not exited yet (`si_pid() == 0`), return `Ok(None)` immediately
                // so `self.child.try_wait()` can never race ahead and reap the PID before
                // `signal_group_once()`.
                let exited = loop {
                    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
                    let rc = unsafe {
                        libc::waitid(
                            libc::P_PID,
                            self.child.id() as libc::id_t,
                            &mut info,
                            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                        )
                    };
                    if rc == 0 {
                        // SAFETY: `waitid` succeeded and populated `info`.
                        break unsafe { info.si_pid() != 0 };
                    }
                    let err = std::io::Error::last_os_error();
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    if err.raw_os_error() == Some(libc::ENOSYS) {
                        // Kernel/sandbox without `waitid`: fall back to `try_wait` without
                        // signaling after reap.
                        let status = self.child.try_wait()?;
                        if status.is_some() {
                            self.reaped = true;
                        }
                        return Ok(status);
                    }
                    return Err(err);
                };
                if !exited {
                    return Ok(None);
                }
                self.signal_group_once();
            }
            let status = self.child.try_wait()?;
            if status.is_some() {
                self.reaped = true;
            }
            Ok(status)
        }
        #[cfg(not(unix))]
        {
            let status = self.child.try_wait()?;
            if status.is_some() {
                self.reaped = true;
            }
            Ok(status)
        }
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.reaped {
            // Kill the whole group while the leader PID is still un-reaped: helpers it left
            // behind would perturb later measurements or hold the log pipes.
            #[cfg(unix)]
            self.signal_group_once();
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.reaped = true;
        }
    }
}
fn resolve(p: &mut Program) -> Result<()> {
    p.path = fs::canonicalize(&p.path)?;
    if let Some(cwd) = &p.cwd {
        p.cwd = Some(fs::canonicalize(cwd)?);
    }
    Ok(())
}
pub fn run(mut plan: Plan, out: &Path) -> Result<Run> {
    if plan.repetitions == 0
        || plan.repetitions > 10000
        || plan.timeout_ms == 0
        || plan.timeout_ms > 86_400_000
    {
        return Err(error(
            "repetitions 1..10000; timeout-ms 1..86400000 required",
        ));
    }
    plan.contract.insert(
        "runner.log_capture".into(),
        "bounded piped capture v1; reader threads outside worker".into(),
    );
    plan.contract.insert(
        "runner.environment_policy".into(),
        serde_json::to_string(&plan.privacy)?,
    );
    let privacy = plan
        .privacy
        .as_ref()
        .map(|p| p.prepare(&plan))
        .transpose()?;
    validate_variants(&plan)?;
    for p in plan.variants.values_mut() {
        resolve(p)?;
    }
    resolve(&mut plan.candidate)?;
    if let Some(p) = &mut plan.baseline {
        resolve(p)?;
    }
    let mut hashes = BTreeMap::new();
    for p in plan
        .fixtures
        .iter()
        .chain(std::iter::once(&plan.candidate.path))
        .chain(plan.baseline.iter().map(|p| &p.path))
        .chain(plan.variants.values().map(|p| &p.path))
    {
        let p = fs::canonicalize(p)?;
        hashes.insert(p.clone(), hash_file(&p)?);
    }
    let _lease = acquire_lease()?;
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    if out.exists() {
        let empty = fs::read_dir(out)?.next().is_none();
        if !empty {
            return Err(error(format!(
                "output directory already exists and is not empty: {}",
                out.display()
            )));
        }
    } else {
        fs::create_dir(out)?;
    }
    fs::create_dir(out.join("logs"))?;
    let mut result = Run::new();
    let mut protocol_seen = false;
    let mut disabled_cases: Vec<String> = Vec::new();
    let mut presentation = airbug_bench::presentation::Consensus::default();
    let mut formatting = airbug_bench::measurement::ProcessFormatting::default();
    if let Some(policy) = &privacy {
        let env: BTreeMap<_, _> = policy
            .environment()
            .iter()
            .filter(|(k, _)| !plan.privacy.as_ref().unwrap().secret_env.contains(k))
            .collect();
        let environment = serde_json::to_string(&env)?;
        plan.contract
            .insert("runner.allowed_environment".into(), environment.clone());
        result
            .provenance
            .insert("allowed_environment".into(), environment);
    }
    result.provenance.extend(
        plan.provenance
            .iter()
            .map(|(k, v)| (format!("user.{k}"), v.clone())),
    );
    result
        .provenance
        .insert("runner".into(), env!("CARGO_PKG_VERSION").into());
    result.environment.insert(
        "host".into(),
        std::env::var("HOSTNAME").unwrap_or_else(|_| {
            Command::new("hostname")
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().into())
                .unwrap_or("unknown".into())
        }),
    );
    if let Ok(o) = Command::new("uname").arg("-r").output() {
        result.environment.insert(
            "kernel".into(),
            String::from_utf8_lossy(&o.stdout).trim().into(),
        );
    }
    result.notes.push("Sequential processes; AB/BA order balanced. Whole-process wall includes startup and polling (1 ms). Global lease covers bench only; thermals, frequency and other applications are uncontrolled. Inherited environment is not fully captured; use explicit plan.env for relevant settings.".into());
    result
        .provenance
        .insert("input_hashes".into(), serde_json::to_string(&hashes)?);
    if let Some(privacy) = &privacy {
        privacy.reject_literals(&result)?;
    }
    let schedule = schedule(&plan);
    if let Some(policy) = &plan.privacy {
        policy.prepare(&plan)?;
        result.notes.push("Explicit environment allowlist enabled. Secret values redacted literally and JSON-escaped before log persistence. Encoded or transformed disclosures are outside this policy.".into());
    }
    write_new(&out.join("plan.json"), &plan)?;
    result
        .provenance
        .insert("plan.sha256".into(), hash_file(&out.join("plan.json"))?);
    write_new(&out.join("schedule.json"), &schedule)?;
    write_new(
        &out.join("status.json"),
        &serde_json::json!({"state":"running"}),
    )?;
    let total_processes = schedule.len();
    progress(out, 0, total_processes, "")?;
    // Sampled between processes only; nothing here runs while a process is measured.
    let mut host = crate::host::Probe::new();
    host.observe(0);
    let experiment_start = Instant::now();
    let mut execution = (|| -> Result<()> {
        for e in schedule {
            if CANCELLED.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(error("run cancelled"));
            }
            let observation_start = result.observations.len();
            let p = if e.variant == "baseline" {
                plan.baseline.as_ref().unwrap()
            } else if e.variant == "candidate" {
                &plan.candidate
            } else {
                &plan.variants[&e.variant]
            };
            let stdout = out
                .join("logs")
                .join(format!("{}-{}.stdout", e.process, e.variant));
            let stderr = out
                .join("logs")
                .join(format!("{}-{}.stderr", e.process, e.variant));
            let mut command = Command::new(&p.path);
            if let Some(policy) = &privacy {
                policy.command(&mut command);
            }
            command
                .args(&p.args)
                .envs(&p.env)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .stdin(Stdio::null());
            if plan.protocol {
                // Cargo bench executables also serve cargo test. Protocol runs
                // request measurements without changing the worker's argv.
                command.env("AIRBUG_BENCH_RUNNER", "1");
            }
            if let Some(c) = &p.cwd {
                command.current_dir(c);
            }
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                command.process_group(0);
            }
            let completed = e.process as usize;
            let eta = if completed > 0 {
                format!(
                    "~{:.0}s",
                    experiment_start.elapsed().as_secs_f64() / completed as f64
                        * (total_processes - completed) as f64
                )
            } else {
                "estimating".into()
            };
            eprintln!(
                "bench: process {}/{} {} · ETA {}",
                completed + 1,
                total_processes,
                e.variant,
                eta
            );
            progress(out, completed, total_processes, &e.variant)?;
            let start = Instant::now();
            let mut heartbeat = Instant::now();
            // Declare capture before child: error unwinding kills the process group before joining pipes.
            let mut logs = crate::privacy::Logs::new();
            let mut child = ChildGuard::new(command.spawn()?);
            let needles = privacy.as_ref().map(|p| p.needles()).unwrap_or_default();
            logs.start(child.child.stdout.take().unwrap(), &stdout, needles.clone())?;
            logs.start(child.child.stderr.take().unwrap(), &stderr, needles)?;
            loop {
                if CANCELLED.load(std::sync::atomic::Ordering::Relaxed) {
                    return Err(error("run cancelled"));
                }
                if fs::metadata(&stdout)?.len() > 64 * 1024 * 1024
                    || fs::metadata(&stderr)?.len() > 64 * 1024 * 1024
                {
                    return Err(error("worker log exceeds 64 MiB limit"));
                }
                if let Some(status) = child.try_wait()? {
                    if !status.success() {
                        return Err(error(format!(
                            "{} process {} exited {status}; see {}",
                            e.variant,
                            e.process,
                            stderr.display()
                        )));
                    }
                    break;
                }
                if start.elapsed() >= Duration::from_millis(plan.timeout_ms) {
                    return Err(error(format!(
                        "{} process {} timed out",
                        e.variant, e.process
                    )));
                }
                if heartbeat.elapsed() >= Duration::from_secs(1) {
                    use std::io::{Read, Seek, SeekFrom};
                    let mut log = File::open(&stderr)?;
                    let length = log.metadata()?.len();
                    log.seek(SeekFrom::Start(length.saturating_sub(4096)))?;
                    let mut tail = String::new();
                    let _ = log.read_to_string(&mut tail);
                    let phase = tail
                        .lines()
                        .rev()
                        .find(|s| s.starts_with("bench:"))
                        .unwrap_or("worker executing");
                    let phase: String = phase
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(240)
                        .collect();
                    eprintln!(
                        "bench: process {}/{} · {:.0}s elapsed · {}",
                        completed + 1,
                        total_processes,
                        start.elapsed().as_secs_f64(),
                        phase
                    );
                    heartbeat = Instant::now();
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let elapsed = start.elapsed().as_nanos();
            drop(child);
            logs.finish()?;
            // Do not import results from changed inputs, including changes between pairs.
            for (p, expected) in &hashes {
                if hash_file(p)? != *expected {
                    return Err(error(format!("input/binary changed: {}", p.display())));
                }
            }
            if plan.protocol {
                if fs::metadata(&stdout)?.len() > 64 * 1024 * 1024 {
                    return Err(error("worker stdout exceeds 64 MiB protocol limit"));
                }
                let text = fs::read_to_string(&stdout)?;
                let messages: Vec<_> = text
                    .lines()
                    .filter_map(|l| l.strip_prefix("BENCH_RESULT="))
                    .collect();
                if messages.len() != 1 {
                    return Err(error("expected exactly one BENCH_RESULT message"));
                }
                let mut worker: Run = serde_json::from_str(messages[0])?;
                worker.validate()?;
                if let Some(descriptor) = plan.provenance.get("diagnostic.expected_descriptor") {
                    let expected: Case = serde_json::from_str(descriptor)?;
                    if worker.cases != vec![expected] {
                        return Err(error(
                            "profiler worker changed workload descriptor or contract",
                        ));
                    }
                }
                if let Some(case) = plan.provenance.get("diagnostic.expected_case") {
                    if worker.cases.len() != 1 || worker.cases[0].id != *case {
                        return Err(error("profiler worker changed requested case identity"));
                    }
                }
                if worker.status != Status::Complete {
                    return Err(error("worker returned incomplete run"));
                }
                if worker
                    .observations
                    .iter()
                    .any(|o| o.variant != "candidate" || o.process != 0 || o.pair.is_some())
                {
                    return Err(error(
                        "protocol worker must have one local process, candidate variant and no pair IDs",
                    ));
                }
                for note in &worker.notes {
                    if !result.notes.contains(note) {
                        result.notes.push(note.clone());
                    }
                }
                result.provenance.insert(
                    format!("worker.{}", e.process),
                    serde_json::to_string(&worker.provenance)?,
                );
                for c in &mut worker.cases {
                    c.contract.insert(
                        "worker_environment".into(),
                        serde_json::to_string(&worker.environment)?,
                    );
                    for (k, v) in &plan.contract {
                        c.contract.insert(format!("experiment.{k}"), v.clone());
                    }
                    c.contract.insert(
                        "fixture_hashes".into(),
                        serde_json::to_string(
                            &plan
                                .fixtures
                                .iter()
                                .map(|p| Ok((p.to_string_lossy().to_string(), hash_file(p)?)))
                                .collect::<Result<BTreeMap<_, _>>>()?,
                        )?,
                    );
                }
                if let Some(expected) = plan.provenance.get("session.expected_cases") {
                    let expected: Vec<Case> = serde_json::from_str(expected)?;
                    if worker.cases != expected {
                        return Err(error(
                            "resumed worker context/contracts differ from parent session",
                        ));
                    }
                }
                presentation.observe(&worker)?;
                formatting.observe(&worker, e.process, &e.variant)?;
                let worker_disabled: Vec<String> = worker
                    .provenance
                    .get("sampling.disabled_cases")
                    .map(|value| serde_json::from_str(value))
                    .transpose()?
                    .unwrap_or_default();
                if !protocol_seen {
                    result.cases = worker.cases;
                    disabled_cases = worker_disabled;
                    result.provenance.remove("sampling.disabled_cases");
                    if !disabled_cases.is_empty() {
                        result.provenance.insert(
                            "sampling.disabled_cases".into(),
                            serde_json::to_string(&disabled_cases)?,
                        );
                    }
                    protocol_seen = true;
                } else if result.cases != worker.cases || disabled_cases != worker_disabled {
                    return Err(error(
                        "worker cases/contracts or disabled cases changed across processes",
                    ));
                }
                presentation.save(&mut result)?;
                for mut w in worker.worker_allocations {
                    w.process = e.process;
                    w.variant = e.variant.clone();
                    result.worker_allocations.push(w);
                }
                for mut w in worker.worker_timings {
                    w.process = e.process;
                    w.variant = e.variant.clone();
                    result.worker_timings.push(w);
                }
                for mut o in worker.observations {
                    o.process = e.process;
                    o.pair = e.pair;
                    o.variant = e.variant.clone();
                    result.observations.push(o);
                }
            } else {
                if result.cases.is_empty() {
                    let mut contract = plan.contract.clone();
                    contract.insert(
                        "completion".into(),
                        "process exit; launch and supervisor polling included".into(),
                    );
                    contract.insert(
                        "fixture_hashes".into(),
                        serde_json::to_string(
                            &plan
                                .fixtures
                                .iter()
                                .map(|p| Ok((p.to_string_lossy().to_string(), hash_file(p)?)))
                                .collect::<Result<BTreeMap<_, _>>>()?,
                        )?,
                    );
                    result.cases.push(Case {
                        id: "process".into(),
                        contract,
                        metrics: vec![Metric::duration(
                            "wall",
                            "whole process incl startup and polling",
                            "process_total",
                        )],
                    });
                }
                result.observations.push(Observation {
                    worker_work_totals: Default::default(),
                    work_totals: Default::default(),
                    case: "process".into(),
                    metric: "wall".into(),
                    variant: e.variant.clone(),
                    process: e.process,
                    pair: e.pair,
                    sequence: 0,
                    value: Some(elapsed.to_string()),
                    operations: 1,
                    availability: Availability::Available,
                });
            }
            // Per-process journal survives interruption without pretending completion.
            write_new(
                &out.join(format!("partial-{}.json", e.process)),
                &serde_json::json!({"process": e.process,"observations": &result.observations[observation_start..]}),
            )?;
            progress(out, e.process as usize + 1, total_processes, &e.variant)?;
            host.observe(e.process + 1);
        }
        Ok(())
    })();
    if !host.samples().is_empty() {
        write_new(&out.join("host.json"), &host.samples())?;
        result
            .provenance
            .insert("host.sha256".into(), hash_file(&out.join("host.json"))?);
        result.notes.extend(host.notes());
    }
    if execution.is_ok() {
        if let Some(path) = plan.candidate.env.get("BENCH_MEMORY_OUTPUT") {
            match airbug_bench::memory::Profile::load(Path::new(path)) {
                Ok(_) => {
                    result
                        .provenance
                        .insert("memory.sha256".into(), hash_file(Path::new(path))?);
                }
                Err(e) => {
                    execution = Err(error(format!("memory profile missing or invalid: {e}")));
                }
            }
        }
    }
    result.status = if CANCELLED.load(std::sync::atomic::Ordering::Relaxed) {
        Status::Cancelled
    } else if execution.is_ok() {
        Status::Complete
    } else {
        Status::Failed
    };
    if execution.is_ok() {
        if let Err(e) = formatting
            .save(&mut result)
            .and_then(|()| result.validate())
        {
            result.status = Status::Failed;
            execution = Err(e);
        }
    }
    if let Err(e) = &execution {
        result.notes.push(e.to_string());
    }
    if let Some(privacy) = &privacy {
        privacy.reject_literals(&result)?;
    }
    write_new(&out.join("run.json"), &result)?;
    let status = serde_json::json!({"state":result.status,"error":execution.as_ref().err().map(|e|e.to_string())});
    write_new(&out.join("status-final.json"), &status)?;
    execution?;
    result.validate()?;
    Ok(result)
}

/// Read-only preflight. Never invokes the workload or writes the output directory.
pub fn preflight(mut plan: Plan, out: &Path) -> Result<serde_json::Value> {
    if out.exists() {
        let empty = fs::read_dir(out)?.next().is_none();
        if !empty {
            return Err(error("output already exists"));
        }
    }
    if plan.repetitions == 0
        || plan.repetitions > 10000
        || plan.timeout_ms == 0
        || plan.timeout_ms > 86400000
    {
        return Err(error("invalid repetitions/timeout"));
    }
    if let Some(policy) = &plan.privacy {
        policy.prepare(&plan)?;
    }
    validate_variants(&plan)?;
    let mut hashes = BTreeMap::new();
    for p in std::iter::once(&mut plan.candidate)
        .chain(plan.baseline.iter_mut())
        .chain(plan.variants.values_mut())
    {
        resolve(p)?;
        if !p.path.is_file() {
            return Err(error("program must be a file"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if fs::metadata(&p.path)?.permissions().mode() & 0o111 == 0 {
                return Err(error("program is not executable"));
            }
        }
        if p.cwd.as_ref().is_some_and(|p| !p.is_dir()) {
            return Err(error("cwd is not a directory"));
        }
        hashes.insert(p.path.clone(), hash_file(&p.path)?);
        for v in p.env.values_mut() {
            *v = "<set; value omitted in preview>".into();
        }
    }
    for fixture in &plan.fixtures {
        let p = fs::canonicalize(fixture)?;
        hashes.insert(p.clone(), hash_file(&p)?);
    }
    let mut parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    while !parent.exists() {
        parent = parent
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
    }
    if !parent.is_dir() {
        return Err(error("output ancestor is not a directory"));
    }
    let space = Command::new("df")
        .arg("-k")
        .arg(parent)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    let order = schedule(&plan);
    Ok(
        serde_json::json!({"plan":plan,"order":order,"hashes":hashes,"output":out,"disk_space_kib":space,"capabilities":{"clock":"Instant","unix_process_group":cfg!(unix),"gpu":"scenario-owned; not probed"},"note":"No workload executed. Actual worker cases/driver capabilities are not inferred from a binary. Worker --dry-run lists registered Suite cases."}),
    )
}

fn validate_variants(plan: &Plan) -> Result<()> {
    if plan
        .start_pair
        .checked_add(plan.repetitions)
        .is_none_or(|n| n > 10000)
    {
        return Err(error("pair budget exceeds 10000"));
    }
    if plan.variants.len() > 14 || (!plan.variants.is_empty() && plan.baseline.is_none()) {
        return Err(error(
            "additional variants require baseline; at most 16 total variants",
        ));
    }
    for name in plan.variants.keys() {
        if name.is_empty()
            || name == "baseline"
            || name == "candidate"
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(error("invalid or reserved variant name"));
        }
    }
    if !plan.variants.is_empty()
        && (plan.repetitions as usize) % (2 * (plan.variants.len() + 2)) != 0
    {
        return Err(error(
            "multi-variant repetitions must be a multiple of twice the variant count (balanced reversed rotations)",
        ));
    }
    Ok(())
}
fn schedule(plan: &Plan) -> Vec<Entry> {
    let mut schedule = vec![];
    for pair in plan.start_pair..plan.start_pair + plan.repetitions {
        let mut names = if plan.baseline.is_some() {
            vec!["baseline".to_string(), "candidate".to_string()]
        } else {
            vec!["candidate".to_string()]
        };
        names.extend(plan.variants.keys().cloned());
        if plan.variants.is_empty() {
            if pair % 2 == 1 {
                names.reverse();
            }
        } else {
            let n = names.len();
            names.rotate_left(pair as usize % n);
            if (pair as usize / n) % 2 == 1 {
                names.reverse();
            }
        }
        for variant in names {
            schedule.push(Entry {
                process: schedule.len() as u32,
                pair: plan.baseline.as_ref().map(|_| pair),
                variant,
            });
        }
    }
    schedule
}

pub(crate) fn acquire_lease() -> Result<Lease> {
    // Store the per-user lock inside a private 0700 user directory rather than a predictable
    // top-level `/tmp/bench-<user>.lock` path, preventing symlink clobber and local DoS.
    let lock_dir = lease_lock_dir()?;
    let lock = lock_dir.join("bench.lock");
    let mut opts = OpenOptions::new();
    opts.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut lock_file = opts
        .open(&lock)
        .map_err(|e| error(format!("cannot open {}: {e}", lock.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = lock_file
            .metadata()
            .map_err(|e| error(format!("cannot stat {}: {e}", lock.display())))?;
        // SAFETY: `geteuid()` is a thread-safe, side-effect-free POSIX syscall.
        let euid = unsafe { libc::geteuid() };
        if !meta.is_file() || meta.uid() != euid {
            return Err(error(format!(
                "refusing untrusted lease lock file {}",
                lock.display()
            )));
        }
    }
    lock_file.try_lock().map_err(|e| {
        error(format!(
            "cannot acquire {}: {e}; another runner may be active",
            lock.display()
        ))
    })?;
    let _ = lock_file.set_len(0);
    use std::io::Write;
    writeln!(lock_file, "pid={}", std::process::id())?;
    Ok(Lease(lock_file))
}

fn lease_lock_dir() -> Result<std::path::PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        // SAFETY: `geteuid()` is thread-safe and cannot fail.
        let euid = unsafe { libc::geteuid() };
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("airbug-bench-{euid}"));
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder
            .create(&dir)
            .map_err(|e| error(format!("cannot create {}: {e}", dir.display())))?;
        let meta = std::fs::symlink_metadata(&dir)
            .map_err(|e| error(format!("cannot stat {}: {e}", dir.display())))?;
        if meta.file_type().is_symlink() || !meta.is_dir() || meta.uid() != euid {
            return Err(error(format!(
                "refusing untrusted lease directory {}",
                dir.display()
            )));
        }
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        Ok(dir)
    }
    #[cfg(not(unix))]
    {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join("airbug-bench-lease");
        std::fs::create_dir_all(&dir)
            .map_err(|e| error(format!("cannot create {}: {e}", dir.display())))?;
        Ok(dir)
    }
}
