//! Heartbeat stack metrics agent.
//! Collects system metrics and POSTs to Heartbeat API.

use std::collections::HashMap;
use std::env;
use std::process::Command;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use serde::Serialize;

/// Per-container memory snapshot from `docker stats`. Fed into the
/// `containers_memory` jsonb column on stack_health_snapshots, which powers
/// the Memory tab's per-container breakdown.
#[derive(Debug, Default, Serialize, Clone)]
struct ContainerMemory {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory_used_mb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory_limit_mb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cpu_pct: Option<f64>,
}

/// Metrics collected from the host, matching StackMetricsService keys.
#[derive(Debug, Default, Serialize)]
struct Metrics {
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_total_gb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_used_gb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_avail_gb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_use_pct: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    docker_containers_running: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    docker_images_size_gb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory_total_gb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory_used_gb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    load_avg_1m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    uptime_seconds: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    containers_memory: Vec<ContainerMemory>,
}

impl Metrics {
    fn to_value_map(&self) -> HashMap<String, serde_json::Value> {
        let mut m = HashMap::new();
        if let Some(v) = self.disk_total_gb {
            m.insert("disk_total_gb".into(), serde_json::json!(round2(v)));
        }
        if let Some(v) = self.disk_used_gb {
            m.insert("disk_used_gb".into(), serde_json::json!(round2(v)));
        }
        if let Some(v) = self.disk_avail_gb {
            m.insert("disk_avail_gb".into(), serde_json::json!(round2(v)));
        }
        if let Some(v) = self.disk_use_pct {
            m.insert("disk_use_pct".into(), serde_json::json!(v));
        }
        if let Some(v) = self.docker_containers_running {
            m.insert("docker_containers_running".into(), serde_json::json!(v));
        }
        if let Some(v) = self.docker_images_size_gb {
            m.insert("docker_images_size_gb".into(), serde_json::json!(round2(v)));
        }
        if let Some(v) = self.memory_total_gb {
            m.insert("memory_total_gb".into(), serde_json::json!(round2(v)));
        }
        if let Some(v) = self.memory_used_gb {
            m.insert("memory_used_gb".into(), serde_json::json!(round2(v)));
        }
        if let Some(v) = self.load_avg_1m {
            m.insert("load_avg_1m".into(), serde_json::json!(round2(v)));
        }
        if let Some(v) = self.uptime_seconds {
            m.insert("uptime_seconds".into(), serde_json::json!(v));
        }
        if !self.containers_memory.is_empty() {
            m.insert("containers_memory".into(), serde_json::json!(self.containers_memory));
        }
        m
    }
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn run_cmd(args: &[&str]) -> Option<String> {
    let output = Command::new(args[0]).args(&args[1..]).output().ok()?;
    if output.status.success() {
        String::from_utf8(output.stdout).ok()
    } else {
        None
    }
}

fn collect_disk(metrics: &mut Metrics) {
    let out = run_cmd(&["sh", "-c", "df -B1 / 2>/dev/null | tail -1 | awk '{print $2,$3,$4,$5}'"]);
    let out = match out {
        Some(s) => s,
        None => return,
    };
    let parts: Vec<&str> = out.trim().split_whitespace().collect();
    if parts.len() < 4 {
        return;
    }
    let total = match parts[0].parse::<u64>() {
        Ok(n) => n as f64 / (1024_f64.powi(3)),
        Err(_) => return,
    };
    let used = match parts[1].parse::<u64>() {
        Ok(n) => n as f64 / (1024_f64.powi(3)),
        Err(_) => return,
    };
    let avail = match parts[2].parse::<u64>() {
        Ok(n) => n as f64 / (1024_f64.powi(3)),
        Err(_) => return,
    };
    let pct = match parts[3].trim_end_matches('%').parse::<u32>() {
        Ok(n) => n,
        Err(_) => return,
    };
    metrics.disk_total_gb = Some(total);
    metrics.disk_used_gb = Some(used);
    metrics.disk_avail_gb = Some(avail);
    metrics.disk_use_pct = Some(pct);
}

fn parse_docker_size(s: &str) -> f64 {
    let s = s.trim();
    let mut idx = 0;
    let bytes: Vec<u8> = s.bytes().collect();
    while idx < bytes.len() && (bytes[idx].is_ascii_digit() || bytes[idx] == b'.') {
        idx += 1;
    }
    let num_str = std::str::from_utf8(&bytes[..idx]).unwrap_or("");
    let val = f64::from_str(num_str).unwrap_or(0.0);
    let unit: String = bytes[idx..].iter().map(|&b| b as char).collect::<String>().to_uppercase();
    if unit.starts_with('K') {
        val / (1024.0 * 1024.0)
    } else if unit.starts_with('M') {
        val / 1024.0
    } else if unit.starts_with('G') {
        val
    } else if unit.starts_with('T') {
        val * 1024.0
    } else if unit.starts_with('B') || unit.is_empty() {
        val / (1024.0 * 1024.0 * 1024.0)
    } else {
        val
    }
}

fn collect_docker(metrics: &mut Metrics) {
    let out = run_cmd(&[
        "sh", "-c",
        "docker system df --format '{{.Type}}\t{{.TotalCount}}\t{{.Active}}\t{{.Size}}\t{{.Reclaimable}}' 2>/dev/null",
    ]);
    if let Some(stdout) = out {
        for line in stdout.lines().filter(|l| !l.is_empty()) {
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() >= 4 && cols[0] == "Images" {
                metrics.docker_images_size_gb = Some(round2(parse_docker_size(cols[3])));
                break;
            }
        }
    }

    let out = run_cmd(&["sh", "-c", "docker ps -q 2>/dev/null | wc -l"]);
    if let Some(stdout) = out {
        if let Ok(n) = stdout.trim().parse::<u32>() {
            metrics.docker_containers_running = Some(n);
        }
    }

    collect_container_memory(metrics);
}

/// Parses `docker stats --no-stream` output for per-container memory + cpu.
/// MemUsage is shaped like "123.4MiB / 512MiB"; MemPerc / CPUPerc come with a
/// trailing %. We tolerate "--" / "0B" entries (container just started).
fn collect_container_memory(metrics: &mut Metrics) {
    let out = run_cmd(&[
        "sh", "-c",
        "docker stats --no-stream --format '{{.Name}}\t{{.MemUsage}}\t{{.MemPerc}}\t{{.CPUPerc}}' 2>/dev/null",
    ]);
    let stdout = match out {
        Some(s) => s,
        None => return,
    };
    for line in stdout.lines().filter(|l| !l.is_empty()) {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 4 {
            continue;
        }
        let name = cols[0].trim().to_string();
        if name.is_empty() {
            continue;
        }
        let (used_mb, limit_mb) = parse_mem_usage(cols[1]);
        let mem_pct = parse_pct(cols[2]);
        let cpu_pct = parse_pct(cols[3]);
        metrics.containers_memory.push(ContainerMemory {
            name,
            memory_used_mb: used_mb.map(|v| round2(v)),
            memory_limit_mb: limit_mb.map(|v| round2(v)),
            memory_pct: mem_pct.map(|v| round2(v)),
            cpu_pct: cpu_pct.map(|v| round2(v)),
        });
    }
}

/// "123.4MiB / 512MiB" → (Some(123.4), Some(512.0)) in MB.
fn parse_mem_usage(s: &str) -> (Option<f64>, Option<f64>) {
    let parts: Vec<&str> = s.split('/').map(str::trim).collect();
    let used = parts.first().and_then(|p| parse_bytes_to_mb(p));
    let limit = parts.get(1).and_then(|p| parse_bytes_to_mb(p));
    (used, limit)
}

fn parse_bytes_to_mb(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() || s == "--" || s == "0B" {
        return None;
    }
    let bytes: Vec<u8> = s.bytes().collect();
    let mut idx = 0;
    while idx < bytes.len() && (bytes[idx].is_ascii_digit() || bytes[idx] == b'.') {
        idx += 1;
    }
    let num_str = std::str::from_utf8(&bytes[..idx]).ok()?;
    let val = f64::from_str(num_str).ok()?;
    let unit: String = bytes[idx..].iter().map(|&b| b as char).collect::<String>().to_uppercase();
    // docker stats reports MiB/GiB (binary) — close enough to MB/GB for the dashboard
    let mb = if unit.starts_with("KIB") || unit.starts_with("KB") || unit.starts_with('K') {
        val / 1024.0
    } else if unit.starts_with("MIB") || unit.starts_with("MB") || unit.starts_with('M') {
        val
    } else if unit.starts_with("GIB") || unit.starts_with("GB") || unit.starts_with('G') {
        val * 1024.0
    } else if unit.starts_with("TIB") || unit.starts_with("TB") || unit.starts_with('T') {
        val * 1024.0 * 1024.0
    } else if unit.starts_with('B') || unit.is_empty() {
        val / (1024.0 * 1024.0)
    } else {
        return None;
    };
    Some(mb)
}

fn parse_pct(s: &str) -> Option<f64> {
    let s = s.trim().trim_end_matches('%');
    if s.is_empty() || s == "--" {
        return None;
    }
    f64::from_str(s).ok()
}

fn collect_memory(metrics: &mut Metrics) {
    let out = run_cmd(&["sh", "-c", "free -b 2>/dev/null | grep Mem | awk '{print $2,$3}'"]);
    let out = match out {
        Some(s) => s,
        None => return,
    };
    let parts: Vec<&str> = out.trim().split_whitespace().collect();
    if parts.len() >= 2 {
        if let (Ok(total), Ok(used)) = (
            parts[0].parse::<u64>(),
            parts[1].parse::<u64>(),
        ) {
            metrics.memory_total_gb = Some(total as f64 / (1024_f64.powi(3)));
            metrics.memory_used_gb = Some(used as f64 / (1024_f64.powi(3)));
        }
    }
}

fn collect_load(metrics: &mut Metrics) {
    if let Ok(s) = std::fs::read_to_string("/proc/loadavg") {
        if let Some(first) = s.split_whitespace().next() {
            if let Ok(v) = first.parse::<f64>() {
                metrics.load_avg_1m = Some(round2(v));
            }
        }
    }
}

fn collect_uptime(metrics: &mut Metrics) {
    if let Ok(s) = std::fs::read_to_string("/proc/uptime") {
        if let Some(first) = s.split_whitespace().next() {
            if let Ok(secs) = first.parse::<f64>() {
                metrics.uptime_seconds = Some(secs as u64);
            }
        }
    }
}

fn collect_metrics() -> Metrics {
    let mut m = Metrics::default();
    collect_disk(&mut m);
    collect_docker(&mut m);
    collect_memory(&mut m);
    collect_load(&mut m);
    collect_uptime(&mut m);
    m
}

#[derive(Serialize)]
struct MetricsPayload {
    stack_id: u64,
    metrics: HashMap<String, serde_json::Value>,
    collected_at: String,
}

#[derive(Serialize)]
struct AlertPayload {
    stack_id: u64,
    alert_type: String,
    severity: String,
    message: String,
    metadata: HashMap<String, serde_json::Value>,
}

fn submit_metrics(
    client: &Client,
    base_url: &str,
    token: &str,
    stack_id: u64,
    metrics: &Metrics,
    collected_at: &chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    // /api/agents/health_snapshots is the canonical endpoint on the control
    // plane (matches the plugin endpoint shape). /api/agents/metrics is kept
    // as an alias so older heartbeat backends keep working without rebuild.
    let url = format!("{}/api/agents/health_snapshots", base_url.trim_end_matches('/'));
    let payload = MetricsPayload {
        stack_id,
        metrics: metrics.to_value_map(),
        collected_at: collected_at.to_rfc3339(),
    };
    let res = client
        .post(&url)
        .header("Authorization", format!("Bearer {}", token))
        .header("Content-Type", "application/json")
        .json(&payload)
        .send()
        .map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        let body = res.text().unwrap_or_default();
        return Err(format!("metrics POST {}: {}", res.status(), body));
    }
    Ok(())
}

fn submit_alert(
    client: &Client,
    base_url: &str,
    token: &str,
    stack_id: u64,
    alert_type: &str,
    severity: &str,
    message: &str,
    metadata: HashMap<String, serde_json::Value>,
) -> Result<(), String> {
    let url = format!("{}/api/agents/alerts", base_url.trim_end_matches('/'));
    let payload = AlertPayload {
        stack_id,
        alert_type: alert_type.to_string(),
        severity: severity.to_string(),
        message: message.to_string(),
        metadata,
    };
    let res = client
        .post(&url)
        .header("Authorization", format!("Bearer {}", token))
        .header("Content-Type", "application/json")
        .json(&payload)
        .send()
        .map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        let body = res.text().unwrap_or_default();
        return Err(format!("alerts POST {}: {}", res.status(), body));
    }
    Ok(())
}

fn main() {
    // The agent posts to the control plane (OWNSTACK_API_URL) by preference
    // because that's what populates stack_health_snapshots — the dashboard's
    // source of truth for the Memory/Disk tabs. HEARTBEAT_API_URL is still
    // accepted (and used as a secondary target) for older heartbeat
    // installations.
    let ownstack_url = env::var("OWNSTACK_API_URL").ok().filter(|s| !s.is_empty());
    let heartbeat_url = env::var("HEARTBEAT_API_URL").ok().filter(|s| !s.is_empty());
    if ownstack_url.is_none() && heartbeat_url.is_none() {
        eprintln!("OWNSTACK_API_URL or HEARTBEAT_API_URL is required");
        std::process::exit(1);
    }
    let token = env::var("AGENT_TOKEN").unwrap_or_else(|_| {
        eprintln!("AGENT_TOKEN is required");
        std::process::exit(1);
    });
    let stack_id: u64 = env::var("STACK_ID")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| {
            eprintln!("STACK_ID is required and must be a number");
            std::process::exit(1);
        });
    let interval_secs: u64 = env::var("INTERVAL_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(60);

    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .expect("build HTTP client");

    let running = Arc::new(AtomicBool::new(true));
    let running_for_handler = running.clone();
    ctrlc_handler(running_for_handler);

    // Cooldown between same-type alerts (1 hour)
    let alert_cooldown = Duration::from_secs(3600);
    let mut last_critical = Option::<Instant>::None;
    let mut last_warning = Option::<Instant>::None;

    // Post to control plane first, heartbeat second. Errors on one don't
    // block the other — different services, different failure modes.
    let targets: Vec<String> = [ownstack_url.as_ref(), heartbeat_url.as_ref()]
        .iter()
        .filter_map(|o| o.map(|s| s.to_string()))
        .collect();

    while running.load(Ordering::SeqCst) {
        let metrics = collect_metrics();
        let collected_at = chrono::Utc::now();

        for url in &targets {
            if let Err(e) = submit_metrics(&client, url, &token, stack_id, &metrics, &collected_at) {
                eprintln!("submit metrics to {}: {}", url, e);
            }
        }

        if let Some(pct) = metrics.disk_use_pct {
            let now = Instant::now();
            let mut meta = HashMap::new();
            meta.insert("disk_use_pct".into(), serde_json::json!(pct));
            if pct >= 90 {
                let ok = last_critical.map(|t| now.duration_since(t) >= alert_cooldown).unwrap_or(true);
                if ok {
                    let mut all_ok = true;
                    for url in &targets {
                        if submit_alert(&client, url, &token, stack_id, "disk_critical", "critical",
                            &format!("Disk usage above 90% ({}%)", pct), meta.clone()).is_err() {
                            all_ok = false;
                        }
                    }
                    if all_ok { last_critical = Some(now); }
                }
            } else if pct >= 80 {
                let ok = last_warning.map(|t| now.duration_since(t) >= alert_cooldown).unwrap_or(true);
                if ok {
                    let mut all_ok = true;
                    for url in &targets {
                        if submit_alert(&client, url, &token, stack_id, "disk_warning", "warning",
                            &format!("Disk usage above 80% ({}%)", pct), meta.clone()).is_err() {
                            all_ok = false;
                        }
                    }
                    if all_ok { last_warning = Some(now); }
                }
            }
        }

        for _ in 0..interval_secs {
            if !running.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

fn ctrlc_handler(running: Arc<AtomicBool>) {
    ctrlc::set_handler(move || {
        running.store(false, Ordering::SeqCst);
    })
    .expect("set ctrl-c handler");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_round2() {
        assert_eq!(round2(1.234), 1.23);
        assert_eq!(round2(1.235), 1.24);
        assert_eq!(round2(0.0), 0.0);
        assert_eq!(round2(10.999), 11.0);
    }

    #[test]
    fn test_parse_docker_size() {
        assert!((parse_docker_size("1.5GB") - 1.5).abs() < 1e-9);
        assert!((parse_docker_size("500MB") - 500.0 / 1024.0).abs() < 1e-6);
        assert!((parse_docker_size("2TB") - 2048.0).abs() < 1e-9);
        assert!((parse_docker_size("100KB") - 100.0 / (1024.0 * 1024.0)).abs() < 1e-9);
        assert!(parse_docker_size("invalid").abs() < 1e-9);
    }
}
