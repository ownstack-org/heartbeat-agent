# Heartbeat Agent

Lightweight Rust binary that collects stack metrics (disk, docker, memory, load) and POSTs them to the Heartbeat API. Used by OwnStack to monitor provisioned stacks.

**License:** MIT

## Build from Source

We publish pre-built binaries, but you can build from source if you prefer to verify the code yourself.

### Prerequisites

- [Rust](https://rustup.rs/) (stable, 1.83+ recommended) — `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`

### Quick build (same architecture)

```bash
git clone https://github.com/ownstack-org/heartbeat-agent.git
cd heartbeat-agent
cargo build --release
# Binary: target/release/heartbeat-agent
```

### Cross-compile for Linux (from macOS or Windows)

For amd64 Linux (most cloud VMs):

```bash
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
# Binary: target/x86_64-unknown-linux-musl/release/heartbeat-agent
```

Linux host may need `musl-tools`:

```bash
sudo apt install musl-tools   # Debian/Ubuntu
```

For arm64 Linux (e.g. Graviton, some ARM instances):

```bash
rustup target add aarch64-unknown-linux-musl
cargo build --release --target aarch64-unknown-linux-musl
# Binary: target/aarch64-unknown-linux-musl/release/heartbeat-agent
```

### Static binary (no glibc dependency)

```bash
./build-static.sh
# Output: target/x86_64-unknown-linux-musl/release/heartbeat-agent
```

### Verify the build

```bash
./target/release/heartbeat-agent --help 2>/dev/null || true
# Agent has no CLI flags; it reads env vars. A quick run will fail with "HEARTBEAT_API_URL is required" — that's expected.
HEARTBEAT_API_URL=x AGENT_TOKEN=x STACK_ID=1 timeout 2 ./target/release/heartbeat-agent || true
```

## Environment

| Variable | Required | Default | Description |
|----------|----------|---------|-------------|
| `HEARTBEAT_API_URL` | Yes | - | Base URL (e.g. `https://heartbeat.example.com`) |
| `AGENT_TOKEN` | Yes | - | Agent token from Heartbeat stack |
| `STACK_ID` | Yes | - | OwnStack stack ID (numeric) |
| `INTERVAL_SECS` | No | 60 | Collection interval in seconds |

## Metrics

- **disk_total_gb**, **disk_used_gb**, **disk_avail_gb**, **disk_use_pct** — from `df`
- **docker_containers_running** — from `docker ps -q`
- **docker_images_size_gb** — from `docker system df`
- **memory_total_gb**, **memory_used_gb** — from `free`
- **load_avg_1m** — from `/proc/loadavg`
- **uptime_seconds** — from `/proc/uptime`

## Alerts

- Disk ≥90% → POST to `/api/agents/alerts` with severity `critical`
- Disk ≥80% and <90% → POST with severity `warning`

## Run

```bash
HEARTBEAT_API_URL=https://heartbeat.example.com \
AGENT_TOKEN=hbagent_xxx \
STACK_ID=123 \
./heartbeat-agent
```

## Installation (OwnStack)

OwnStack stacks use the one-liner install script:

```bash
curl -sSL https://heartbeat.ownstack.org/install.sh | \
  HEARTBEAT_API_URL=https://heartbeat.ownstack.org \
  AGENT_TOKEN=<token> \
  STACK_ID=<id> \
  bash
```

To build from source instead of downloading a pre-built binary (e.g. for audit/trust):

```bash
curl -sSL https://heartbeat.ownstack.org/install.sh | \
  HEARTBEAT_API_URL=https://heartbeat.ownstack.org \
  AGENT_TOKEN=<token> \
  STACK_ID=<id> \
  BUILD_FROM_SOURCE=1 \
  bash
```

This clones this repo and builds locally.

### Pre-built binaries

Pre-built binaries are published to [GitHub Releases](https://github.com/ownstack-org/heartbeat-agent/releases) for linux/amd64 and linux/arm64. The install script downloads from there by default. If no release exists yet, the script automatically falls back to building from source. Set `DOWNLOAD_URL` to override the download URL (e.g. for a private mirror).

## Releasing

1. Update version in `Cargo.toml` if needed
2. Commit, then tag: `git tag v0.1.0`
3. Push tag: `git push origin v0.1.0`
4. GitHub Actions builds amd64/arm64 binaries and creates the release

Commit `Cargo.lock` for reproducible builds (`cargo build --release` generates it).
