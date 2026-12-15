#!/usr/bin/env bash
# Run in the Windows cross-build container on the Soflution VPS.
set -euo pipefail
target=x86_64-pc-windows-gnu
out="${CARGO_TARGET_DIR:-target}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
linker="$out/link-windows"
cat > "$linker" <<'LINKER'
#!/usr/bin/env bash
exec x86_64-w64-mingw32-gcc -static "$@"
LINKER
chmod +x "$linker"
export COURLY_REQUIRE_WINRES=1
cargo rustc --release --locked --target "$target" -p runner --bin courly -- -C "linker=$linker" -C strip=symbols
exe="$out/$target/release/courly.exe"
x86_64-w64-mingw32-objdump -p "$exe" | grep 'DLL Name:' > "$out/imports.txt"
if grep -iE 'lib(gcc|stdc|winpthread)|msys-|cygwin' "$out/imports.txt"; then
    echo 'Portable binary depends on an external runtime' >&2
    exit 1
fi
version=$(sed -n '/^\[workspace.package\]/,/^\[workspace.lints/{s/^version = "\([0-9.]*\)"$/\1/p;}' Cargo.toml)
test -n "$version"
folder="courly-$version-windows-x64-portable"
stage=$(mktemp -d "$out/pack.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/$folder"
cp "$exe" LICENSE NOTICE "$stage/$folder/"
(cd "$stage" && zip -q -9 -r "$folder.zip" "$folder")
mv "$stage/$folder.zip" "$out/"
sha256sum "$out/$folder.zip"
