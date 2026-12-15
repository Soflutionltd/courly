#!/usr/bin/env bash
# On the signing host, after checking the VPS artifact and testing the executable.
set -euo pipefail
archive="${1:?Pass the absolute path of the portable Windows ZIP}"
version=$(sed -n '/^\[workspace.package\]/,/^\[workspace.lints/{s/^version = "\([0-9.]*\)"$/\1/p;}' Cargo.toml)
test -n "$version"
test "$(basename "$archive")" = "courly-$version-windows-x64-portable.zip"
test -s "$archive"
unzip -tq "$archive"
npx --offline --yes @tauri-apps/cli@2.12.4 signer sign \
  --private-key-path "$HOME/.tauri/courly_updater.key" --password "" \
  --app-version "$version" "$archive" >/dev/null
python3 - "$archive" "$version" <<'PY'
import base64, datetime, hashlib, json, pathlib, re, subprocess, sys
archive, version = pathlib.Path(sys.argv[1]), sys.argv[2]
root = archive.parent
signature = pathlib.Path(str(archive) + '.sig').read_text().strip()
key = re.search(r'const PUBLIC_KEY: &str = "([^"]+)"', pathlib.Path('crates/app/src/updater.rs').read_text())[1]
public = root / 'courly.pub'
sigfile = root / 'courly.minisig'
public.write_bytes(base64.b64decode(key, validate=True))
sigfile.write_bytes(base64.b64decode(signature, validate=True))
subprocess.run(['minisign', '-Vm', str(archive), '-p', str(public), '-x', str(sigfile)], check=True)
comment = sigfile.read_text().splitlines()[2].removeprefix('trusted comment: ')
if 'version:' + version not in comment.split('\t'):
    raise ValueError('Signed version mismatch')
manifest = {
    'version': version,
    'notes': 'Courly now checks mail routing first for Microsoft 365 and Google Workspace. When the provider is clear, sign-in skips website discovery. Includes mailbox identity checks and improvements to search, composing, and reconnecting accounts.',
    'pub_date': datetime.datetime.now(datetime.timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ'),
    'platforms': {'windows-x86_64': {
        'signature': signature,
        'url': 'https://github.com/Soflutionltd/courly/releases/download/windows/' + archive.name,
    }},
}
(root / 'latest.json').write_text(json.dumps(manifest, indent=2) + '\n')
(root / 'SHA256SUMS.txt').write_text(hashlib.sha256(archive.read_bytes()).hexdigest() + '  ' + archive.name + '\n')
PY
