#!/usr/bin/env python3
"""Fail packaging when versions or application identity diverge."""
import json, pathlib, tomllib
root = pathlib.Path(__file__).resolve().parents[1]
package = json.loads((root / 'package.json').read_text(encoding='utf-8'))
config = json.loads((root / 'src-tauri/tauri.conf.json').read_text(encoding='utf-8'))
cargo = tomllib.loads((root / 'src-tauri/Cargo.toml').read_text(encoding='utf-8'))
lock = tomllib.loads((root / 'src-tauri/Cargo.lock').read_text(encoding='utf-8'))
locked_app = next(p for p in lock['package'] if p['name'] == cargo['package']['name'])
assert package['version'] == config['version'] == cargo['package']['version'], 'Release version mismatch'
assert package['version'] == locked_app['version'], 'Cargo.lock application version mismatch'
assert config['identifier'] == 'cc.conch.app', 'Changing application identity loses access to existing data'
assert config['productName'] == 'Conch', 'Installer requires the canonical application name'
development = json.loads((root / 'src-tauri/tauri.dev.conf.json').read_text(encoding='utf-8'))
assert development['identifier'] == 'cc.conch.development', 'Development must have its own data and credential scope'
assert development['productName'] != config['productName'], 'Development must be visibly separate from the installed app'
assert 'tauri.dev.conf.json' in package['scripts']['desktop:dev'], 'Development launch must apply the isolation overlay'
print('Release identity and versions match:', package['version'])
