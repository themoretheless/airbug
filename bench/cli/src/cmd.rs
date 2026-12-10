//! Command orchestration for cargo-airbug-bench.
use crate::args::{Action, BaselineAction, Cli, Uncertainty};
use crate::{
    artifacts, experiment_report, forma, git_run, matrix, project, revisions, runner, sessions,
};
use airbug_bench::{analysis, report, *};
use clap::{CommandFactory, Parser};
use std::{fs::OpenOptions, io::Write, path::PathBuf, process::Command};

pub(crate) fn output(text: &str, path: Option<PathBuf>) -> Result<()> {
    if let Some(p) = path {
        let mut f = OpenOptions::new().create_new(true).write(true).open(p)?;
        f.write_all(text.as_bytes())?;
    } else {
        println!("{text}");
    }
    Ok(())
}
pub(crate) fn execute() -> Result<i32> {
    let mut args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|x| x == "airbug-bench") {
        args.remove(1);
    }
    let cli = Cli::parse_from(args);
    let load = |p: PathBuf| Run::load(project::resolve(&cli.store, &p)?);
    match cli.command {
        Action::Matrix { plan, output, .. } => {
            let matrix = serde_json::from_slice(&std::fs::read(plan)?)?;
            crate::shared_store::session(&output, || matrix::run(matrix, &output))?
        }
        Action::Bisect {
            repo,
            good,
            bad,
            target,
            manifest_path,
            repetitions,
            max_commits,
            offline,
            output,
            args,
        } => revisions::run(revisions::Search {
            repo: &repo,
            good: &good,
            bad: &bad,
            target: &target,
            manifest: &manifest_path,
            out: &output,
            repetitions,
            max_commits,
            offline,
            args,
        })?,
        Action::Resume { run, output } => {
            let source = project::resolve(&cli.store, &run)?;
            crate::shared_store::session(&output, || sessions::resume(&source, &output))?
        }
        Action::Profile {
            run,
            case,
            profiler,
            output,
            args,
        } => sessions::profile(
            &project::resolve(&cli.store, &run)?,
            &case,
            &profiler,
            args,
            &output,
        )?,
        Action::Retention { keep, apply } => println!(
            "{}",
            serde_json::to_string_pretty(&sessions::retention(&cli.store, keep, apply)?)?
        ),
        Action::Diagnose { run } => {
            let path = project::resolve(&cli.store, &run)?;
            let r = Run::load(&path)?;
            // The runner leaves the machine's state beside the run, where it could read it.
            let directory = if path.is_dir() {
                path.clone()
            } else {
                path.parent().unwrap_or(&path).to_path_buf()
            };
            let host: Option<Vec<crate::host::Sample>> = std::fs::read(directory.join("host.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok());
            let host = host.map(|samples| crate::host::correlate(&r, &samples));
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &serde_json::json!({"spread_and_drift":diagnostics::diagnose(&r)?,"order":diagnostics::order_effects(&r)?,"host":host,"status":r.status,"unavailable_observations":r.observations.iter().filter(|o|o.availability!=Availability::Available).count(),"interpretation":"Descriptive thresholds; missing observations excluded and counted. No causal or significance inference."})
                )?
            );
        }
        Action::Pilot {
            run,
            precision,
            max_processes,
        } => println!(
            "{}",
            serde_json::to_string_pretty(&diagnostics::pilot(
                &load(run)?,
                precision,
                max_processes
            )?)?
        ),
        Action::Deadlines {
            run,
            case,
            metric,
            hz,
        } => println!(
            "{}",
            serde_json::to_string_pretty(&diagnostics::deadlines(
                &load(run)?,
                &case,
                &metric,
                &hz
            )?)?
        ),
        Action::Multi {
            run,
            reference,
            threshold,
            alpha,
        } => println!(
            "{}",
            serde_json::to_string_pretty(&analysis::compare_multi(
                &load(run)?,
                &reference,
                threshold,
                alpha
            )?)?
        ),
        Action::PrReport { run, output: path } => {
            let r = load(run)?;
            let base = r
                .provenance
                .get("user.git.baseline")
                .ok_or_else(|| error("base revision absent; use git-compare"))?;
            let head = r
                .provenance
                .get("user.git.candidate")
                .ok_or_else(|| error("head revision absent; use git-compare"))?;
            let rows = analysis::compare(&r, None, 5., 0.05)?;
            output(
                &format!(
                    "## Benchmark comparison\n\nBase: `{}`\nHead: `{}`\n\n{}\n\nFixed process-pair design, 5% practical margin, 95% family confidence. Inconclusive means insufficient evidence, not equivalence. Workload contracts and metric scopes are part of the attached run artifact.\n",
                    report::escape(base),
                    report::escape(head),
                    report::comparison(&rows)
                ),
                Some(path),
            )?;
        }
        Action::ExportPreview { run } => {
            let resolved = project::resolve(&cli.store, &run)?;
            let r = Run::load(&resolved)?;
            let notes = artifacts::notes(&cli.store, &resolved)?;
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &serde_json::json!({"file_bytes":{"run.json":std::fs::metadata(if resolved.is_dir(){resolved.join("run.json")}else{resolved.clone()})?.len(),"report.html":report::html_run(&r)?.len(),"notes.json":serde_json::to_string_pretty(&notes)?.len()},"run_id":r.id,"cases":r.cases.len(),"observations":r.observations.len(),"environment_keys":r.environment.keys().collect::<Vec<_>>(),"provenance_keys":r.provenance.keys().collect::<Vec<_>>(),"notes":notes.len(),"included":["run.json: all contracts, environment, provenance, observations and notes","report.html: derived report","notes.json: sidecar user notes"],"excluded":["worker logs","binaries","fixtures","plan"],"review":"Inspect run and notes before sharing. Preview does not certify absence of unknown or transformed secrets."})
                )?
            );
        }

        Action::Profiles => println!(
            "quick: 8 samples × 1 ms + 10 ms warmup/case; smoke only\nnormal: 30 × 5 ms + 50 ms warmup/case\nthorough: 100 × 10 ms + 200 ms warmup/case\nUse worker --profile NAME after --. CLI --repetitions controls independent processes separately. Profiles do not guarantee confidence/precision."
        ),
        Action::History {
            json,
            status,
            limit,
        } => {
            let mut rows = artifacts::history(&cli.store)?;
            if let Some(status) = &status {
                rows.retain(|r| r.status.eq_ignore_ascii_case(status));
            }
            if let Some(limit) = limit {
                if rows.len() > limit {
                    rows.drain(0..rows.len() - limit);
                }
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                for r in rows {
                    println!(
                        "{} {} {} {}",
                        r.id,
                        r.status,
                        r.path.display(),
                        r.error.unwrap_or_default()
                    );
                }
            }
        }
        Action::Context {
            baseline,
            candidate,
            json,
        } => {
            let (a, b) = (load(baseline)?, load(candidate)?);
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&artifacts::context_diff(&a, &b))?
                );
            } else {
                println!("{}", artifacts::context(&a, &b));
            }
        }
        Action::Trend {
            case,
            metric,
            json,
            output: path,
        } => {
            if json {
                output(
                    &serde_json::to_string_pretty(&artifacts::trend_points(
                        &cli.store, &case, &metric,
                    )?)?,
                    path,
                )?;
            } else {
                let text = artifacts::trend(&cli.store, &case, &metric)?;
                let text = if path
                    .as_ref()
                    .is_some_and(|p| p.extension().is_some_and(|x| x == "html"))
                {
                    artifacts::trend_html(&text)
                } else {
                    text
                };
                output(&text, path)?;
            }
        }
        Action::Export {
            run,
            format,
            output: path,
        } => output(&artifacts::export(&load(run)?, &format)?, Some(path))?,
        Action::Bundle { run, output } => {
            artifacts::bundle(&cli.store, &project::resolve(&cli.store, &run)?, &output)?
        }
        Action::Unpack { bundle, output } => artifacts::unpack(&bundle, &output)?,
        Action::Note { run, text } => {
            artifacts::note(&cli.store, &project::resolve(&cli.store, &run)?, &text)?
        }
        Action::Notes { run, json } => {
            let notes = artifacts::notes(&cli.store, &project::resolve(&cli.store, &run)?)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&notes)?);
            } else {
                for n in notes {
                    println!("{}: {}", n.created_ns, n.text);
                }
            }
        }
        Action::Preflight { plan, output } => println!(
            "{}",
            serde_json::to_string_pretty(&runner::preflight(
                serde_json::from_slice(&std::fs::read(plan)?)?,
                &output
            )?)?
        ),
        Action::GitCompare {
            repo,
            baseline,
            candidate,
            target,
            manifest_path,
            repetitions,
            offline,
            output,
            args,
        } => git_run::run(git_run::Request {
            repo: &repo,
            base: &baseline,
            head: &candidate,
            target: &target,
            manifest: &manifest_path,
            output: &output,
            repetitions,
            offline,
            args,
        })?,
        Action::Ci {
            provider,
            output: path,
        } => output(crate::ci_templates::render(&provider)?, Some(path))?,
        Action::Init {
            name,
            manifest_path,
            library_path,
        } => project::init(manifest_path.as_deref(), library_path.as_deref(), &name)?,
        Action::Discover {
            manifest_path,
            offline,
            json,
        } => {
            let targets = project::discover(manifest_path.as_deref(), offline)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&targets)?);
            } else {
                for t in targets {
                    println!(
                        "{}/{} [{}]",
                        t.package,
                        t.name,
                        if t.registered {
                            "bench"
                        } else {
                            "unregistered; not auto-run"
                        }
                    );
                }
            }
        }
        Action::Bench {
            manifest_path,
            offline,
            target,
            repetitions,
            timeout_ms,
            output: out,
            mut args,
        } => {
            if out.exists() {
                return Err(error("output directory already exists"));
            }
            if repetitions == 0 || repetitions > 10000 || timeout_ms == 0 {
                return Err(error("invalid repetitions/timeout"));
            }
            let mut targets = project::discover(manifest_path.as_deref(), offline)?;
            for requested in &target {
                if !targets
                    .iter()
                    .any(|t| t.registered && format!("{}/{}", t.package, t.name) == *requested)
                {
                    return Err(error(format!("registered target not found: {requested}")));
                }
            }
            targets.retain(|t| {
                t.registered
                    && (target.is_empty() || target.contains(&format!("{}/{}", t.package, t.name)))
            });
            if targets.is_empty() {
                return Err(error(
                    "no registered targets; use init or package.metadata.airbug_bench.targets",
                ));
            }
            // Complete all compilation before taking any measurements.
            let builds = targets
                .iter()
                .map(|t| project::build(t, offline))
                .collect::<Result<Vec<_>>>()?;
            if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::create_dir(&out)?;
            model::write_new(&out.join("targets.json"), &targets)?;
            if !args.iter().any(|s| s == "--json") {
                args.push("--json".into());
            }
            crate::shared_store::session(&out, || {
                for (i, (t, path)) in targets.iter().zip(builds).enumerate() {
                    let directory = out.join(format!("{i}-{}-{}", t.package, t.name));
                    eprintln!(
                        "bench: target {}/{} {}/{}",
                        i + 1,
                        targets.len(),
                        t.package,
                        t.name
                    );
                    let run = runner::run(
                        runner::Plan {
                            privacy: None,
                            variants: Default::default(),
                            start_pair: 0,
                            candidate: runner::Program {
                                path,
                                args: args.clone(),
                                env: Default::default(),
                                cwd: t.manifest.parent().map(|p| p.to_path_buf()),
                            },
                            baseline: None,
                            repetitions,
                            timeout_ms,
                            protocol: true,
                            fixtures: vec![],
                            contract: Default::default(),
                            provenance: Default::default(),
                        },
                        &directory,
                    )?;
                    println!("{}\nSaved {}", report::markdown(&run)?, directory.display());
                }
                Ok(())
            })?;
        }
        Action::Baseline { action } => match action {
            BaselineAction::Save {
                name,
                run,
                replace,
                retain,
            } => {
                let mode = if replace {
                    airbug_bench::baseline::SaveMode::Replace
                } else if retain {
                    airbug_bench::baseline::SaveMode::Retain
                } else {
                    airbug_bench::baseline::SaveMode::Create
                };
                project::save_baseline(&cli.store, &name, &run, mode)?
            }
            BaselineAction::List => project::baselines(&cli.store)?,
        },
        Action::Gate {
            run,
            config,
            baseline,
            json,
            uncertainty,
        } => {
            let config = serde_json::from_slice(&std::fs::read(config)?)?;
            let run = load(run)?;
            let baseline = baseline.map(load).transpose()?;
            let rows = budget::evaluate(&config, &run, baseline.as_ref())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                for row in &rows {
                    println!(
                        "{} / {}: {} — {}",
                        row.case, row.metric, row.decision, row.detail
                    );
                }
            }
            let code = budget::exit_code(&rows);
            if code == 2
                && rows
                    .iter()
                    .all(|r| r.decision == "passed" || r.decision == "inconclusive")
                && !matches!(uncertainty, Uncertainty::Fail)
            {
                if matches!(uncertainty, Uncertainty::Warn) {
                    eprintln!(
                        "bench: warning: inconclusive budgets allowed by policy; no proof of equivalence"
                    );
                }
                return Ok(0);
            }
            return Ok(code);
        }
        Action::Run {
            plan,
            program,
            baseline,
            repetitions,
            timeout_ms,
            protocol,
            dry_run,
            memory,
            hub,
            output: out_arg,
            args,
            ..
        } => {
            if plan.is_some()
                && (program.is_some()
                    || baseline.is_some()
                    || !args.is_empty()
                    || protocol
                    || repetitions != 12
                    || timeout_ms != 60000)
            {
                return Err(error("--plan cannot be combined with command overrides"));
            }
            let title = plan
                .as_ref()
                .and_then(|p| p.file_stem())
                .map(|s| s.to_string_lossy().into_owned())
                .or_else(|| {
                    program
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .map(|s| s.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| "airbug-bench".into());
            let (out, reg) =
                crate::hub::resolve_output(hub.as_deref(), out_arg, &title, Some(&title))?;
            let mut plan = if let Some(p) = plan {
                serde_json::from_slice(&std::fs::read(p)?)?
            } else {
                let p = program.ok_or_else(|| error("provide --plan or --program"))?;
                let program = |p| runner::Program {
                    path: p,
                    args: args.clone(),
                    env: Default::default(),
                    cwd: None,
                };
                runner::Plan {
                    privacy: None,
                    variants: Default::default(),
                    start_pair: 0,
                    candidate: program(p),
                    baseline: baseline.map(program),
                    repetitions,
                    timeout_ms,
                    protocol,
                    fixtures: vec![],
                    contract: Default::default(),
                    provenance: Default::default(),
                }
            };
            if let Some(reg) = &reg {
                let otel_attr = crate::hub::otel_resource_attributes(&reg.hub_id, &reg.run_id);
                for p in std::iter::once(&mut plan.candidate)
                    .chain(plan.baseline.iter_mut())
                    .chain(plan.variants.values_mut())
                {
                    p.env
                        .entry("OTEL_RESOURCE_ATTRIBUTES".into())
                        .or_insert_with(|| otel_attr.clone());
                }
            }
            if memory {
                if plan.baseline.is_some() || !plan.variants.is_empty() {
                    return Err(error("memory profiling requires a single candidate"));
                }
                plan.repetitions = 1;
                plan.candidate.env.insert(
                    "BENCH_MEMORY_OUTPUT".into(),
                    std::env::current_dir()?
                        .join(&out)
                        .join("memory.json")
                        .to_string_lossy()
                        .into(),
                );
                plan.provenance.insert(
                    "session.policy".into(),
                    "memory profiler; diagnostic only".into(),
                );
            }
            if dry_run {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&runner::preflight(plan, &out)?)?
                );
                return Ok(0);
            }
            runner::preflight(plan.clone(), &out)?;
            let announced = crate::shared_store::announce(&out);
            let result = runner::run(plan, &out);
            if let Some(announced) = announced {
                announced.finish(&out, result.is_ok());
            }
            if out.join("run.json").is_file() {
                let doc = experiment_report::build(experiment_report::Options {
                    source: &out,
                    baseline: None,
                    store: &cli.store,
                    title: "Benchmark results",
                    threshold: 5.0,
                    alpha: 0.05,
                })?;
                output(&doc.html()?, Some(out.join("report.html")))?;
                output(
                    &serde_json::to_string_pretty(&doc)?,
                    Some(out.join("report.json")),
                )?;
                output(&doc.markdown()?, Some(out.join("report.md")))?;
                println!("Saved results and reports: {}", out.display());
            }
            result?;
            if memory {
                airbug_bench::memory::Profile::load(&out.join("memory.json"))?;
            }
        }
        Action::ImportForma {
            source,
            output: out,
        } => {
            let run = forma::import(&source)?;
            run.save_new(&out)?;
            println!(
                "Imported {} cases / {} observations → {}",
                run.cases.len(),
                run.observations.len(),
                out.display()
            );
        }
        Action::Serve { .. } => {
            return Err(error(
                "the bench web interface moved into the hub: run `cargo airbug serve` and open \
                 http://127.0.0.1:8790/#/runs",
            ));
        }
        Action::Analyze {
            run,
            resamples,
            confidence_level,
            analysis_seed,
            bootstrap_distributions,
            no_plots,
            summary_scale,
            format,
            output: path,
        } => {
            if no_plots && format != "html" {
                return Err(error("--no-plots requires --format html"));
            }
            if summary_scale.is_some() && format != "html" {
                return Err(error("--summary-scale requires --format html"));
            }
            let scale = if summary_scale.as_deref() == Some("logarithmic") {
                airbug_bench::viz::charts::AxisScale::Logarithmic
            } else {
                airbug_bench::viz::charts::AxisScale::Linear
            };
            let overrides = airbug_bench::bootstrap::Options {
                resamples,
                confidence_level,
                seed: analysis_seed,
            };
            let run = load(run)?;
            let report =
                airbug_bench::bootstrap::analyze_saved(&run, overrides, bootstrap_distributions)?;
            let text = match format.as_str() {
                "html" if no_plots => {
                    airbug_bench::report::html(&airbug_bench::bootstrap::markdown(&report))
                        .replace("<!--CHARTS-->", "")
                        .replace("<!--DETAILS-->", "")
                }
                "html" => airbug_bench::bootstrap::html_with_case_scales(
                    &report,
                    summary_scale.as_ref().map(|_| scale),
                    &airbug_bench::presentation::load_scales(&run)?,
                ),
                "markdown" => airbug_bench::bootstrap::markdown(&report),
                _ => serde_json::to_string_pretty(&report)?,
            };
            output(&text, path)?;
        }
        Action::Report {
            run,
            baseline,
            title,
            threshold,
            alpha,
            no_plots,
            summary_parameter,
            summary_estimator,
            summary_scale,
            output: path,
        } => {
            if (no_plots || summary_parameter.is_some() || summary_scale.is_some())
                && path
                    .as_ref()
                    .and_then(|p| p.extension())
                    .and_then(|e| e.to_str())
                    != Some("html")
            {
                return Err(error("summary charts require an .html output path"));
            }
            let scale = if summary_scale.as_deref() == Some("logarithmic") {
                airbug_bench::viz::charts::AxisScale::Logarithmic
            } else {
                airbug_bench::viz::charts::AxisScale::Linear
            };
            let summary = summary_parameter
                .as_deref()
                .map(|parameter| report::SummaryPlot {
                    estimator: if summary_estimator.as_deref() == Some("mean") {
                        airbug_bench::summary::Estimator::Mean
                    } else {
                        airbug_bench::summary::Estimator::ProcessMedian
                    },
                    parameter,
                    scale: if summary_scale.as_deref() == Some("logarithmic") {
                        airbug_bench::viz::charts::AxisScale::Logarithmic
                    } else {
                        airbug_bench::viz::charts::AxisScale::Linear
                    },
                });
            let doc = experiment_report::build(experiment_report::Options {
                source: &run,
                baseline: baseline.as_deref(),
                store: &cli.store,
                title: &title,
                threshold,
                alpha,
            })?;
            let text = match path
                .as_ref()
                .and_then(|p| p.extension())
                .and_then(|e| e.to_str())
            {
                Some("html") => {
                    if no_plots {
                        doc.html_without_plots()?
                    } else {
                        doc.html_with_scale(
                            summary.as_ref(),
                            summary_scale.as_ref().map(|_| scale),
                        )?
                    }
                }
                Some("json") => serde_json::to_string_pretty(&doc)?,
                Some("md") | None => doc.markdown()?,
                _ => return Err(error("report output extension must be .html, .json or .md")),
            };
            output(&text, path)?;
        }
        Action::List { run, filter, json } => {
            let r = load(run)?;
            if json {
                // Group observations once: scanning them for every case is
                // O(cases × observations) on large runs.
                let mut grouped: std::collections::HashMap<&str, Vec<&Observation>> =
                    std::collections::HashMap::new();
                for observation in &r.observations {
                    grouped
                        .entry(observation.case.as_str())
                        .or_default()
                        .push(observation);
                }
                let mut rows = vec![];
                for c in r.cases.iter().filter(|c| c.id.contains(&filter)) {
                    let obs = grouped
                        .get(c.id.as_str())
                        .map(Vec::as_slice)
                        .unwrap_or_default();
                    let available = obs
                        .iter()
                        .filter(|o| o.availability == Availability::Available)
                        .count();
                    let processes: std::collections::BTreeSet<u32> =
                        obs.iter().map(|o| o.process).collect();
                    rows.push(serde_json::json!({
                        "case": c.id,
                        "metrics": c.metrics,
                        "observations": obs.len(),
                        "available": available,
                        "processes": processes.len(),
                    }));
                }
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                for c in r.cases {
                    if c.id.contains(&filter) {
                        println!("{}", c.id);
                    }
                }
            }
        }
        Action::Throughput {
            run,
            filter,
            unit,
            max,
            min,
            json,
        } => {
            if let (Some(min), Some(max)) = (min, max) {
                if min > max {
                    return Err(error("--min must not exceed --max"));
                }
            }
            for (name, bound) in [("--max", max), ("--min", min)] {
                if let Some(b) = bound {
                    if !b.is_finite() || b < 0.0 {
                        return Err(error(format!("{name} must be finite and nonnegative")));
                    }
                }
            }
            let r = load(run)?;
            let gating = max.is_some() || min.is_some();
            if gating && r.status != Status::Complete {
                return Err(error("throughput gating requires complete run"));
            }
            let series: Vec<_> = report::throughput(&r)?
                .into_iter()
                .filter(|s| {
                    s.case.contains(&filter) && unit.as_ref().is_none_or(|unit| &s.unit == unit)
                })
                .collect();
            let mut failed = false;
            if gating {
                if series.is_empty() || series.iter().any(|s| s.values.is_empty()) {
                    return Err(error(
                        "throughput budget requires measured values for the selected cases/unit",
                    ));
                }
                let units: std::collections::BTreeSet<_> = series.iter().map(|s| &s.unit).collect();
                if units.len() > 1 {
                    return Err(error(
                        "throughput budget spans multiple units; select --unit",
                    ));
                }
                for s in &series {
                    for &v in &s.values {
                        if max.is_some_and(|m| v > m) {
                            eprintln!(
                                "{} {}: {v} {}/s > {}",
                                s.case,
                                s.variant,
                                s.unit,
                                max.unwrap()
                            );
                            failed = true;
                        }
                        if min.is_some_and(|m| v < m) {
                            eprintln!(
                                "{} {}: {v} {}/s < {}",
                                s.case,
                                s.variant,
                                s.unit,
                                min.unwrap()
                            );
                            failed = true;
                        }
                    }
                }
            }
            if json {
                let rows: Vec<_> = series
                    .iter()
                    .map(|s| {
                        serde_json::json!({
                            "case": s.case,
                            "variant": s.variant,
                            "unit": s.unit,
                            "median": analysis::median(&s.values),
                            "min": s.values.iter().copied().fold(f64::INFINITY, f64::min),
                            "max": s.values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                            "samples": s.values.len(),
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                for s in &series {
                    println!(
                        "{} [{}]: {:.4} {}/s (n={})",
                        s.case,
                        s.variant,
                        analysis::median(&s.values),
                        s.unit,
                        s.values.len()
                    );
                }
            }
            if failed {
                return Ok(1);
            }
        }
        Action::Compare {
            baseline,
            candidate,
            threshold,
            alpha,
            json,
            html,
            no_plots,
            hypothesis_distribution,
            relative_distributions,
            hypothesis_resamples,
            hypothesis_seed,
            uncertainty,
            check,
            filter,
            metric,
            output: path,
        } => {
            let relative_overrides = airbug_bench::bootstrap::Options {
                resamples: hypothesis_resamples,
                seed: hypothesis_seed,
                confidence_level: alpha.map(|alpha| 1. - alpha),
            };
            let alpha = alpha.unwrap_or(0.05);
            let hypothesis_resamples = hypothesis_resamples.unwrap_or(10_000);
            let hypothesis_seed = hypothesis_seed.unwrap_or(0);
            let select = |mut r: Run| -> Result<Run> {
                r.cases.retain(|c| c.id.contains(&filter));
                for c in &mut r.cases {
                    c.metrics.retain(|m| m.id.contains(&metric));
                }
                r.cases.retain(|c| !c.metrics.is_empty());
                if r.cases.is_empty() {
                    return Err(error(
                        "no benchmark cases or metrics match the comparison filters",
                    ));
                }
                // Membership sets keep the filter linear: scanning every case or
                // observation per retained record is O(records × run) on large runs.
                let allowed: std::collections::HashSet<(&str, &str)> = r
                    .cases
                    .iter()
                    .flat_map(|c| {
                        c.metrics
                            .iter()
                            .map(move |m| (c.id.as_str(), m.id.as_str()))
                    })
                    .collect();
                r.observations
                    .retain(|o| allowed.contains(&(o.case.as_str(), o.metric.as_str())));
                let samples: std::collections::HashSet<(&str, &str, u32, u64)> = r
                    .observations
                    .iter()
                    .filter(|o| o.metric == "wall")
                    .map(|o| (o.case.as_str(), o.variant.as_str(), o.process, o.sequence))
                    .collect();
                let enclosing = |case: &str, variant: &str, process: u32, sequence: u64| {
                    samples.contains(&(case, variant, process, sequence))
                };
                r.worker_allocations.retain(|w| {
                    enclosing(w.case.as_str(), w.variant.as_str(), w.process, w.sequence)
                });
                r.worker_timings.retain(|w| {
                    enclosing(w.case.as_str(), w.variant.as_str(), w.process, w.sequence)
                });
                r.validate()?;
                Ok(r)
            };
            let a = select(load(baseline)?)?;
            let b = candidate.map(|p| select(load(p)?)).transpose()?;
            let config = airbug_bench::hypothesis::Config {
                resamples: hypothesis_resamples,
                seed: hypothesis_seed,
            };
            let rows = if (html && !no_plots) || hypothesis_distribution {
                analysis::compare_with_distribution(&a, b.as_ref(), threshold, alpha, config)?
            } else {
                analysis::compare_with_hypothesis(&a, b.as_ref(), threshold, alpha, config)?
            };
            let relative = b
                .as_ref()
                .filter(|_| !json || html || relative_distributions)
                .map(|candidate| {
                    let (fallback, cases) =
                        airbug_bench::bootstrap::saved_settings(candidate, relative_overrides)?;
                    airbug_bench::relative::compare_runs_with_case_configs(
                        &a, candidate, &fallback, &cases,
                    )
                });
            let relative = relative.transpose()?;
            let relative_text = if (!json || html) && !relative_distributions {
                if let Some(relative) = &relative {
                    airbug_bench::relative::markdown(relative)
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            let text = if html && no_plots {
                report::html(&format!("{}\n{relative_text}", report::comparison(&rows)))
                    .replace("<!--CHARTS-->", "")
                    .replace("<!--DETAILS-->", "")
            } else if html {
                let mut document =
                    airbug_bench::hypothesis_plot::html(&rows, "Benchmark comparison")?;
                if let Some(b) = &b {
                    let candidate =
                        airbug_bench::bootstrap::analyze_saved(b, relative_overrides, false)?;
                    let baseline = airbug_bench::bootstrap::analyze_with_case_configs(
                        &a,
                        &candidate.config,
                        &candidate.case_configs,
                        false,
                    )?;
                    document = document.replace(
                        "</main>",
                        &format!(
                            "{}{}{}{}</main>",
                            report::iteration_comparison(&a, b)?,
                            airbug_bench::regression_format::charts(
                                &a,
                                b,
                                &candidate.config,
                                &candidate.case_configs
                            )?,
                            airbug_bench::bootstrap::comparison_charts(&baseline, &candidate),
                            airbug_bench::relative::charts(relative.as_ref().unwrap(), threshold)?
                        ),
                    );
                }
                document.replace(
                    "</main>",
                    &format!("{}</main>", report::html_fragment(&relative_text)),
                )
            } else if relative_distributions {
                let relative = relative
                    .as_ref()
                    .ok_or("relative distributions require two runs")?;
                serde_json::to_string_pretty(&serde_json::json!({
                    "comparisons": rows,
                    "relative": relative,
                }))?
            } else if json {
                serde_json::to_string_pretty(&rows)?
            } else {
                format!("{}\n{relative_text}", report::comparison(&rows))
            };
            output(&text, path)?;
            if check {
                if rows
                    .iter()
                    .any(|r| r.decision == analysis::Decision::Regression)
                {
                    return Ok(1);
                }
                if rows
                    .iter()
                    .any(|r| r.decision == analysis::Decision::Unavailable)
                {
                    return Ok(2);
                }
                if rows
                    .iter()
                    .any(|r| r.decision == analysis::Decision::Inconclusive)
                {
                    if matches!(uncertainty, Uncertainty::Fail) {
                        return Ok(2);
                    }
                    if matches!(uncertainty, Uncertainty::Warn) {
                        eprintln!(
                            "bench: warning: inconclusive comparison allowed by explicit policy; no proof of equivalence"
                        );
                    }
                }
            }
        }
        Action::Build {
            manifest_path,
            offline,
        } => {
            let mut c = Command::new("cargo");
            c.args(["bench", "--no-run"]);
            if let Some(p) = manifest_path {
                c.arg("--manifest-path").arg(p);
            }
            if offline {
                c.arg("--offline");
            }
            if !c.status()?.success() {
                return Err(error("Cargo benchmark build failed"));
            }
        }
        Action::Check {
            run,
            metric,
            max,
            min,
            filter,
        } => {
            if max.is_none() && min.is_none() {
                return Err(error("provide --max and/or --min"));
            }
            for (name, bound) in [("--max", max), ("--min", min)] {
                if let Some(b) = bound {
                    if !b.is_finite() || b < 0.0 {
                        return Err(error(format!("{name} must be finite and nonnegative")));
                    }
                }
            }
            if let (Some(min), Some(max)) = (min, max) {
                if min > max {
                    return Err(error("--min must not exceed --max"));
                }
            }
            let run = load(run)?;
            if run.status != Status::Complete {
                return Err(error("check requires complete run"));
            }
            let mut count = 0;
            let mut failed = false;
            for o in run
                .observations
                .iter()
                .filter(|o| o.metric == metric && o.case.contains(&filter))
            {
                count += 1;
                let mut value = o
                    .number()?
                    .ok_or_else(|| error("required metric unavailable"))?;
                let m = run
                    .cases
                    .iter()
                    .find(|c| c.id == o.case)
                    .unwrap()
                    .metrics
                    .iter()
                    .find(|m| m.id == metric)
                    .unwrap();
                if m.statistic == "batch_total" {
                    value /= o.operations as f64;
                }
                if max.is_some_and(|max| value > max) {
                    eprintln!(
                        "{} {} process {}: {value} {} > {}",
                        o.case,
                        o.variant,
                        o.process,
                        m.unit,
                        max.unwrap()
                    );
                    failed = true;
                }
                if min.is_some_and(|min| value < min) {
                    eprintln!(
                        "{} {} process {}: {value} {} < {}",
                        o.case,
                        o.variant,
                        o.process,
                        m.unit,
                        min.unwrap()
                    );
                    failed = true;
                }
            }
            if count == 0 {
                return Err(error("metric not found"));
            }
            let bounds = match (min, max) {
                (Some(min), Some(max)) => format!("range [{min}, {max}]"),
                (Some(min), None) => format!("absolute min {min}"),
                (None, Some(max)) => format!("absolute max {max}"),
                (None, None) => unreachable!("at least one bound is required"),
            };
            println!(
                "Checked {count} observations; {bounds}. This is a budget check, not a statistical comparison."
            );
            if failed {
                return Ok(1);
            }
        }
        Action::Doctor { json } => {
            let process_tree_cleanup = if cfg!(unix) {
                "Unix process groups"
            } else {
                "direct child only; descendants unsupported"
            };
            let cpu = airbug_bench::cpuid::CpuSignature::detect();
            let simd = airbug_bench::simd::detect();
            let host_sample = crate::host::Probe::new().snapshot(0);
            let msr_accessible = crate::host::Probe::msr_available();
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "airbug-bench": env!("CARGO_PKG_VERSION"),
                        "os": std::env::consts::OS,
                        "arch": std::env::consts::ARCH,
                        "clock": "std::time::Instant",
                        "process_tree_cleanup": process_tree_cleanup,
                        "cpu": cpu,
                        "simd": simd,
                        "host_sample": host_sample,
                        "msr_accessible": msr_accessible,
                        "gpu": "supplied by scenario (not probed)",
                        "window": "supplied by scenario (not probed)",
                        "isolation": "local runner lease only",
                        "statistics": "independent process units required",
                    }))?
                );
            } else {
                println!(
                    "bench {}\nOS: {}\nArch: {}\nCPU: {} ({}, {} logical cores, cache line {}B, simd {}b)\nCPU kHz: {:?}\nMSR accessible: {}\nClock: std::time::Instant\nProcess tree cleanup: {}\nGPU: supplied by scenario (not probed)\nWindow: supplied by scenario (not probed)\nIsolation: local runner lease only\nStatistics: independent process units required",
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    cpu.brand,
                    cpu.vendor,
                    cpu.logical_cores,
                    cpu.cache_line_bytes,
                    simd.max_vector_bits,
                    host_sample.cpu_khz,
                    msr_accessible,
                    process_tree_cleanup
                );
            }
        }
        Action::Completions { shell } => {
            // The installed cargo subcommand binary is `cargo-airbug-bench`; complete against that name.
            let mut cmd = Cli::command();
            let mut buf = Vec::new();
            clap_complete::generate(shell, &mut cmd, "cargo-airbug-bench", &mut buf);
            // A downstream pipe closed early (for example `... | head`) is not our error.
            if let Err(e) = std::io::stdout().write_all(&buf) {
                if e.kind() != std::io::ErrorKind::BrokenPipe {
                    return Err(e.into());
                }
            }
        }
        Action::Presets {
            category,
            json,
            export,
            output: out_path,
        } => {
            if let Some(slug) = export {
                let text = crate::presets::export_json(&slug)?;
                output(&text, out_path)?;
            } else {
                let items = crate::presets::list(category.as_deref());
                let text = if json {
                    serde_json::to_string_pretty(&items)?
                } else {
                    crate::presets::format_text(&items)
                };
                output(&text, out_path)?;
            }
        }
    }
    Ok(0)
}
