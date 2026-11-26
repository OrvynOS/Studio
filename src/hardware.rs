//! The machine this worker runs on, reported by /capabilities.

use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Gpu {
    pub name: String,
    pub memory_gb: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hardware {
    pub cpus: usize,
    pub memory_gb: Option<f64>,
    pub gpus: Vec<Gpu>,
    pub os: String,
    pub arch: String,
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn memory_gb() -> Option<f64> {
    // Container limit first, then the machine's memory (Linux).
    for p in ["/sys/fs/cgroup/memory.max", "/sys/fs/cgroup/memory/memory.limit_in_bytes"] {
        if let Some(n) = std::fs::read_to_string(p).ok().and_then(|s| s.trim().parse::<f64>().ok()) {
            if n < 1e15 {
                return Some(round1(n / (1u64 << 30) as f64));
            }
        }
    }
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb: f64 = info.lines().find(|l| l.starts_with("MemTotal:"))?.split_whitespace().nth(1)?.parse().ok()?;
    Some(round1(kb / (1u64 << 20) as f64))
}

fn gpus() -> Vec<Gpu> {
    let Ok(out) = std::process::Command::new("nvidia-smi").args(["--query-gpu=name,memory.total", "--format=csv,noheader,nounits"]).output() else { return Vec::new() };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let mut parts = l.split(',').map(str::trim);
            let name = parts.next().unwrap_or("").chars().take(120).collect();
            let memory_gb = parts.next().and_then(|m| m.parse::<f64>().ok()).map(|mb| round1(mb / 1024.0));
            Gpu { name, memory_gb }
        })
        .collect()
}

pub fn probe() -> Hardware {
    Hardware {
        cpus: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        memory_gb: memory_gb(),
        gpus: gpus(),
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
    }
}
