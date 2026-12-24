#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
python3 scripts/check-release.py

# Gather available offline Remote Assist probes (Windows x64, macOS arm64, Linux x64) before Tauri signs the bundle.
win_probe="${CONCH_WINDOWS_PROBE:-$PWD/crates/target/x86_64-pc-windows-gnu/release/conch-probe.exe}"
if [[ -z "${CONCH_WINDOWS_PROBE:-}" ]] && command -v x86_64-w64-mingw32-gcc >/dev/null && rustup target list --installed | grep -qx x86_64-pc-windows-gnu; then
  cargo build --manifest-path crates/Cargo.toml --locked --release --bin conch-probe --target x86_64-pc-windows-gnu
fi

mac_probe="${CONCH_MACOS_PROBE:-$PWD/crates/target/release/conch-probe}"
if [[ -z "${CONCH_MACOS_PROBE:-}" && ! -f "$mac_probe" ]]; then
  cargo build --manifest-path crates/Cargo.toml --release --bin conch-probe
fi
if [[ -f "$mac_probe" ]]; then
  /usr/bin/codesign --force --sign - "$mac_probe" >/dev/null 2>&1 || true
fi

linux_probe="${CONCH_LINUX_PROBE:-$PWD/crates/target/x86_64-unknown-linux-musl/release/conch-probe}"

args=()
config="$(python3 - "$win_probe" "$mac_probe" "$linux_probe" <<'PYTHON'
import json, pathlib, struct, sys

win_p, mac_p, linux_p = [pathlib.Path(x) for x in sys.argv[1:4]]
resources = {}

if win_p.is_file():
    data = win_p.read_bytes()
    off = struct.unpack_from('<I', data, 60)[0]
    if data[:2] != b'MZ' or data[off:off+6] != b'PE\0\0\x64\x86' or struct.unpack_from('<H', data, off+24)[0] != 0x20b:
        raise SystemExit('Invalid Windows x64 probe (PE32+ required)')
    resources[str(win_p.resolve())] = 'assist/conch-probe-windows-x64.exe'

if mac_p.is_file():
    data = mac_p.read_bytes()[:4]
    if data not in (b'\xcf\xfa\xed\xfe', b'\xca\xfe\xba\xbe', b'\xfe\xed\xfa\xcf'):
        raise SystemExit('Invalid macOS probe (Mach-O required)')
    resources[str(mac_p.resolve())] = 'assist/conch-probe-macos-arm64'

if linux_p.is_file():
    data = linux_p.read_bytes()[:20]
    if data[:5] != b'\x7fELF\x02' or struct.unpack_from('<H', data, 18)[0] != 0x3e:
        raise SystemExit('Invalid Linux x64 probe (ELF64 x86_64 required)')
    resources[str(linux_p.resolve())] = 'assist/conch-probe-linux-x64'

if resources:
    print(json.dumps({'bundle': {'resources': resources}}))
PYTHON
)"
if [[ -n "$config" ]]; then
  args+=(--config "$config")
fi

pnpm tauri build --bundles app ${args[@]+"${args[@]}"}
APP='src-tauri/target/release/bundle/macos/Conch.app'
# Prefer an explicit Apple identity, then a persistent local code-signing cert ("Conch Local Signing")
# so macOS Keychain pins ACLs to a stable certificate requirement instead of a volatile ad-hoc CDHash.
if [[ -z "${APPLE_SIGNING_IDENTITY:-}" ]]; then
  LOCAL_ID="${CONCH_LOCAL_SIGNING_IDENTITY:-Conch Local Signing}"
  if /usr/bin/security find-identity -v -p codesigning 2>/dev/null | grep -Fq "\"$LOCAL_ID\""; then
    /usr/bin/codesign --force --deep --sign "$LOCAL_ID" --identifier cc.conch.app "$APP"
    echo "Signed with persistent local certificate: $LOCAL_ID (Keychain ACLs persist across upgrades)."
  else
    /usr/bin/codesign --force --sign - --identifier cc.conch.app "$APP"
    echo 'Development ad-hoc signature only: upgrades change CDHash and may require macOS Keychain re-authorization.'
    echo 'Tip: run ./scripts/setup-macos-local-signing.sh once to create a persistent local signing certificate.'
  fi
fi
/usr/bin/codesign --verify --deep --strict "$APP"
