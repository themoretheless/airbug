//! Minimal application that runs in dashboard mode.
//!
//! ```sh
//! cargo airbug up                                   # hub + collector + .airbug/stack.json
//! # or, in another terminal:
//! cargo run -p airbug-hub -- serve --root . --collector
//!
//! AIRBUG_DASHBOARD=1 cargo run -p airbug-dashboard --example app
//! ```
//!
//! Then open `http://127.0.0.1:8790/`: the run shows up in Traces, Metrics,
//! Logs, Profiles, and Issues.

use std::{thread::sleep, time::Duration};

use airbug_dashboard::{
    airbug_err,
    airbug_otel::{
        self, KeyValue, ProfileBatch, ProfileFrame, ProfileSample, Protocol, export_profiles_http,
    },
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dashboard = airbug_dashboard::init("airbug-demo-service")?;
    if !dashboard.is_enabled() {
        eprintln!(
            "dashboard mode is off: launch with `AIRBUG_DASHBOARD=1 cargo run ...` \
             or through `cargo airbug up`"
        );
        return Ok(());
    }

    println!("airbug dashboard: {}", dashboard.hub_url());
    println!(
        "tracing bridge installed: {}",
        dashboard.tracing_installed()
    );

    for order in 1..=3u64 {
        airbug_otel::in_span("airbug.demo", "checkout", || {
            airbug_otel::add_counter(
                "airbug.demo",
                "checkout.requests",
                1,
                &[KeyValue::new("step", "demo")],
            );
            airbug_otel::log_info(
                "airbug.demo",
                format!("processed order {order} through airbug-otel"),
            );
            tracing::info!(order, "processed order through the tracing bridge");

            if order == 2 {
                airbug_err::capture_message("demo: checkout failed once");
            }
        });
        sleep(Duration::from_millis(500));
    }

    // Profiles use the same OTLP collector; the exporter appends
    // `/v1development/profiles` to the guard's base endpoint.
    let profile = ProfileBatch::new("airbug-demo-service", "demo", "ms")
        .duration_nanos(5_000_000)
        .add_sample(ProfileSample::new(
            vec![ProfileFrame::new("handle_checkout", "examples/app.rs", 42)],
            3,
        ))
        .to_proto();
    export_profiles_http(
        dashboard.profiles_endpoint(),
        &profile,
        Protocol::Http,
        false,
    )?;

    println!("flushing and shutting down");
    dashboard.shutdown()?;
    Ok(())
}
