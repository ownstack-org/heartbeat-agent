#!/bin/bash
# Build static binary for linux x86_64.
# Requires: rustup target add x86_64-unknown-linux-musl
# On Debian/Ubuntu: sudo apt install musl-tools
# On macOS cross-compile: brew install filosottile/musl-cross/musl-cross

set -e
cd "$(dirname "$0")"

# Use musl for fully static binary (no glibc dependency)
TARGET="${TARGET:-x86_64-unknown-linux-musl}"
rustup target add "$TARGET" 2>/dev/null || true
cargo build --release --target "$TARGET"
echo "Binary: target/$TARGET/release/heartbeat-agent"
