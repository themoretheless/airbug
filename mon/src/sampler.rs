use std::collections::HashMap;

use crossbeam_channel::Sender;
use sysinfo::{Disks, Networks, ProcessesToUpdate, System};

use crate::gpu::{GpuProvider, GpuSample};

#[derive(Clone, Debug)]
pub struct ProcSample {
    pub pid: u32,
    pub name: String,
    pub cpu: f32,
    pub mem: u64,
    pub read_rate: f64,
    pub write_rate: f64,
}

#[derive(Clone, Debug)]
pub struct Sample {
    pub ts: i64,
    pub cpu_total: f32,
    pub cpu_per_core: Vec<f32>,
    pub mem_used: u64,
    pub mem_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub net_rx_rate: f64,
    pub net_tx_rate: f64,
    pub disk_read_rate: f64,
    pub disk_write_rate: f64,
    pub gpu: Option<GpuSample>,
    pub top_procs: Vec<ProcSample>,
}

pub struct Sampler {
    system: System,
    networks: Networks,
    disks: Disks,
    gpu: Box<dyn GpuProvider + Send>,
    prev_net: Option<(u64, u64)>,
    prev_disk: Option<(u64, u64)>,
    prev_proc_disk: HashMap<u32, (u64, u64)>,
    last_sample_at: Option<std::time::Instant>,
}

impl Sampler {
    pub fn new(gpu: Box<dyn GpuProvider + Send>) -> Self {
        let mut system = System::new_all();
        system.refresh_all();
        let networks = Networks::new_with_refreshed_list();
        let disks = Disks::new_with_refreshed_list();
        Self {
            system,
            networks,
            disks,
            gpu,
            prev_net: None,
            prev_disk: None,
            prev_proc_disk: HashMap::new(),
            last_sample_at: None,
        }
    }

    pub fn sample(&mut self) -> Sample {
        let now = std::time::Instant::now();
        let dt_secs = self
            .last_sample_at
            .replace(now)
            .map(|prev| now.duration_since(prev).as_secs_f64().max(0.001))
            .unwrap_or(1.0);

        self.system.refresh_cpu_all();
        self.system.refresh_memory();
        self.system.refresh_processes(ProcessesToUpdate::All, true);
        self.networks.refresh(true);
        self.disks.refresh(true);

        let cpus = self.system.cpus();
        let cpu_total = self.system.global_cpu_usage();
        let cpu_per_core: Vec<f32> = cpus.iter().map(|c| c.cpu_usage()).collect();

        let mem_used = self.system.used_memory();
        let mem_total = self.system.total_memory();
        let swap_used = self.system.used_swap();
        let swap_total = self.system.total_swap();

        let rx: u64 = self.networks.values().map(|d| d.total_received()).sum();
        let tx: u64 = self.networks.values().map(|d| d.total_transmitted()).sum();
        let (net_rx_rate, net_tx_rate) = match self.prev_net.replace((rx, tx)) {
            Some((prx, ptx)) => (
                (rx.saturating_sub(prx)) as f64 / dt_secs,
                (tx.saturating_sub(ptx)) as f64 / dt_secs,
            ),
            None => (0.0, 0.0),
        };

        let dr: u64 = self.disks.iter().map(|d| d.usage().total_read_bytes).sum();
        let dw: u64 = self
            .disks
            .iter()
            .map(|d| d.usage().total_written_bytes)
            .sum();
        let (disk_read_rate, disk_write_rate) = match self.prev_disk.replace((dr, dw)) {
            Some((pr, pw)) => (
                (dr.saturating_sub(pr)) as f64 / dt_secs,
                (dw.saturating_sub(pw)) as f64 / dt_secs,
            ),
            None => (0.0, 0.0),
        };

        let mut procs: Vec<ProcSample> = self
            .system
            .processes()
            .iter()
            .map(|(pid, p)| {
                let pid_u32 = pid.as_u32();
                let usage = p.disk_usage();
                let (read_rate, write_rate) = match self.prev_proc_disk.get(&pid_u32) {
                    Some(&(pr, pw)) => (
                        usage.total_read_bytes.saturating_sub(pr) as f64 / dt_secs,
                        usage.total_written_bytes.saturating_sub(pw) as f64 / dt_secs,
                    ),
                    None => (0.0, 0.0),
                };
                self.prev_proc_disk
                    .insert(pid_u32, (usage.total_read_bytes, usage.total_written_bytes));
                ProcSample {
                    pid: pid_u32,
                    name: p.name().to_string_lossy().into_owned(),
                    cpu: p.cpu_usage(),
                    mem: p.memory(),
                    read_rate,
                    write_rate,
                }
            })
            .collect();
        self.prev_proc_disk
            .retain(|pid, _| self.system.process(sysinfo::Pid::from_u32(*pid)).is_some());
        procs.sort_by(|a, b| {
            let score = |p: &ProcSample| p.cpu as f64 + (p.mem as f64 / 1_048_576.0) * 0.001;
            score(b)
                .partial_cmp(&score(a))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let top_procs: Vec<ProcSample> = procs.into_iter().take(10).collect();

        // With unified memory the GPU has no pool of its own: it allocates from system RAM.
        let gpu = self.gpu.sample().map(|mut g| {
            if g.unified {
                g.mem_total = mem_total;
            }
            g
        });

        Sample {
            ts: crate::storage::unix_now_secs(),
            cpu_total,
            cpu_per_core,
            mem_used,
            mem_total,
            swap_used,
            swap_total,
            net_rx_rate,
            net_tx_rate,
            disk_read_rate,
            disk_write_rate,
            gpu,
            top_procs,
        }
    }
}

pub fn run_sampler(
    tx: Sender<Sample>,
    db_tx: Sender<Vec<Sample>>,
    gpu: Box<dyn GpuProvider + Send>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    otlp: Option<std::sync::Arc<crate::otlp::OtlpExport>>,
) {
    let mut sampler = Sampler::new(gpu);
    let mut batch: Vec<Sample> = Vec::new();
    loop {
        if stop.load(std::sync::atomic::Ordering::Relaxed) && tx.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        let sample = sampler.sample();
        if let Some(otlp) = &otlp {
            otlp.record(&sample);
        }
        batch.push(sample.clone());
        if batch.len() >= 5 {
            let _ = db_tx.send(std::mem::take(&mut batch));
        }
        let _ = tx.send(sample);
    }
    if !batch.is_empty() {
        let _ = db_tx.send(batch);
    }
}
