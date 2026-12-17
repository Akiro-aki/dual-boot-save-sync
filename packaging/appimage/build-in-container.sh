#!/usr/bin/env bash
# Builds the AppImage inside Ubuntu 22.04 with podman or docker, so it runs on
# distros with an older glibc than this machine's. Output goes to dist/.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
ENGINE="${ENGINE:-$(command -v podman || command -v docker || true)}"
[ -n "$ENGINE" ] || { echo "Install podman or docker first." >&2; exit 1; }
# Cargo's caches live outside the repo so rebuilds are quick.
CACHE="${XDG_CACHE_HOME:-$HOME/.cache}/savesync-appimage"
mkdir -p "$CACHE/cargo" "$CACHE/rustup" "$CACHE/target"

exec "$ENGINE" run --rm \
  -v "$ROOT:/src:z" \
  -v "$CACHE/cargo:/cargo:z" -v "$CACHE/rustup:/rustup:z" -v "$CACHE/target:/target:z" \
  -e CARGO_HOME=/cargo -e RUSTUP_HOME=/rustup -e CARGO_TARGET_DIR=/target \
  -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
  -w /src docker.io/library/ubuntu:22.04 bash -euo pipefail -c '
    export DEBIAN_FRONTEND=noninteractive PATH=/cargo/bin:$PATH
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends build-essential pkg-config perl make curl ca-certificates file >/dev/null
    command -v cargo >/dev/null || curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path
    rustup default stable >/dev/null
    packaging/appimage/build.sh
    chown -R "$HOST_UID:$HOST_GID" dist packaging/appimage/build || true
  '
