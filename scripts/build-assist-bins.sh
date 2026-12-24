#!/usr/bin/env bash
set -euo pipefail

TARGET=""

usage() {
  cat <<'EOF'
Usage: scripts/build-assist-bins.sh [--target <triple>]

Builds the Conch E2EE Remote Assist binaries (conch-relay and conch-probe)
in release mode from crates/Cargo.toml and reports their output paths and sizes.
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --target)
      if [[ $# -lt 2 || -z "$2" ]]; then
        echo "Error: --target requires a Rust target triple." >&2
        usage >&2
        exit 1
      fi
      TARGET="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Error: unknown argument '$1'" >&2
      usage >&2
      exit 1
      ;;
  esac
done

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT_DIR"

BUILD_ARGS=(build --locked --manifest-path crates/Cargo.toml --release --bin conch-relay --bin conch-probe)
if [[ -n "$TARGET" ]]; then
  BUILD_ARGS+=(--target "$TARGET")
fi

echo "==> Building Remote Assist release binaries..."
cargo "${BUILD_ARGS[@]}"

if [[ -n "$TARGET" ]]; then
  OUT_DIR="crates/target/${TARGET}/release"
else
  OUT_DIR="crates/target/release"
fi

EXT=""
if [[ "${TARGET}" == *windows* ]]; then
  EXT=".exe"
elif [[ -z "$TARGET" ]]; then
  case "$(uname -s)" in
    MINGW*|MSYS*|CYGWIN*) EXT=".exe" ;;
  esac
fi

human_size() {
  local file="$1"
  local bytes
  if stat -f%z "$file" >/dev/null 2>&1; then
    bytes="$(stat -f%z "$file")"
  else
    bytes="$(stat -c%s "$file")"
  fi
  awk -v b="$bytes" 'BEGIN {
    split("B KiB MiB GiB", u, " ")
    i = 1
    while (b >= 1024 && i < 4) { b /= 1024; i++ }
    if (i == 1) printf "%d %s", b, u[i]
    else printf "%.2f %s", b, u[i]
  }'
}

echo ""
echo "Built Remote Assist binaries:"
for bin in conch-relay conch-probe; do
  path="${OUT_DIR}/${bin}${EXT}"
  if [[ ! -f "$path" ]]; then
    echo "Error: expected binary not found at $path" >&2
    exit 1
  fi
  printf "  %-14s %s (%s)\n" "$bin" "$path" "$(human_size "$path")"
done
