#!/usr/bin/env bash
# Build, sign, notarize and publish Courly for macOS, as one universal app
# that runs on Apple silicon and Intel Macs.
#
# The release carries two downloads of the same notarized app: Courly.dmg,
# the installer window people download, and Courly.app.tar.gz, which
# installed copies fetch to update themselves (crates/app/src/updater.rs
# reads latest.json from the release).
#
# Usage: scripts/release-macos.sh ["one-line release notes"]
#
# Bump `version` in the workspace Cargo.toml and push that commit first:
# the script refuses to publish a dirty tree or an existing tag.
#
# Needs: gh (write access to the repo), cargo-about, create-dmg and
# rsvg-convert (brew install create-dmg librsvg), both Rust targets
# (rustup target add x86_64-apple-darwin), the Developer ID certificate in
# the login keychain, the App Store Connect API key used for notarization,
# and the updater signing key (backup in 1Password, vault Soflution).
set -euo pipefail

cd "$(dirname "$0")/.."

REPO="Soflutionltd/courly"
APP_NAME="Courly"
BUNDLE_ID="com.soflution.mail"
TOOLCHAIN="+1.99.0"
SIGN_IDENTITY="${SIGN_IDENTITY:-Developer ID Application: Soflution ltd (TB8CC687M3)}"
UPDATER_KEY="${UPDATER_KEY:-$HOME/.tauri/courly_updater.key}"
GOOGLE_OAUTH_JSON="${GOOGLE_OAUTH_JSON:-$HOME/.tauri/courly_google_oauth.json}"
NOTARY_KEY_ID="${NOTARY_KEY_ID:-77ZLGAGK7W}"
NOTARY_ISSUER="${NOTARY_ISSUER:-ab5aeb0f-f6b3-43e8-bf3f-5ed0dc325471}"
NOTARY_KEY="${NOTARY_KEY:-$HOME/.appstoreconnect/private_keys/AuthKey_${NOTARY_KEY_ID}.p8}"
NOTES="${1:-}"

die() {
  echo "error: $*" >&2
  exit 1
}

[[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" ]] || die "run this on an Apple silicon Mac"
[[ -f "$UPDATER_KEY" ]] || die "updater key not found at $UPDATER_KEY"
[[ -f "$NOTARY_KEY" ]] || die "notarization key not found at $NOTARY_KEY"
if [[ -z "${COURLY_GOOGLE_CLIENT_ID:-}" || -z "${COURLY_GOOGLE_CLIENT_SECRET:-}" ]]; then
  [[ -f "$GOOGLE_OAUTH_JSON" ]] || die "Google Desktop OAuth JSON not found at $GOOGLE_OAUTH_JSON (backup in 1Password vault Soflution)"
  COURLY_GOOGLE_CLIENT_ID="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["installed"]["client_id"])' "$GOOGLE_OAUTH_JSON")"
  COURLY_GOOGLE_CLIENT_SECRET="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["installed"]["client_secret"])' "$GOOGLE_OAUTH_JSON")"
  export COURLY_GOOGLE_CLIENT_ID COURLY_GOOGLE_CLIENT_SECRET
fi
gh auth status >/dev/null 2>&1 || die "gh is not authenticated"
command -v create-dmg >/dev/null || die "create-dmg is missing: brew install create-dmg"
command -v rsvg-convert >/dev/null || die "rsvg-convert is missing: brew install librsvg"
TARGETS=(aarch64-apple-darwin x86_64-apple-darwin)
for target in "${TARGETS[@]}"; do
  rustup "$TOOLCHAIN" target list --installed | grep -qx "$target" ||
    die "Rust target $target is missing: rustup target add $target --toolchain ${TOOLCHAIN#+}"
done
git diff --quiet HEAD || die "uncommitted changes; commit and push first"

VERSION="$(cargo "$TOOLCHAIN" metadata --no-deps --format-version 1 |
  python3 -c 'import json, sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "runner"))')"
TAG="v${VERSION}"
COMMIT="$(git rev-parse HEAD)"
git fetch -q origin
git merge-base --is-ancestor "$COMMIT" origin/main || die "HEAD is not pushed to origin/main"
if gh release view "$TAG" --repo "$REPO" >/dev/null 2>&1; then
  die "$TAG is already published; bump the version in Cargo.toml"
fi
[[ -n "$NOTES" ]] || NOTES="${APP_NAME} ${VERSION}"

OUT="target/release-macos"
APP="${OUT}/${APP_NAME}.app"
ARCHIVE="${OUT}/${APP_NAME}.app.tar.gz"
DMG="${OUT}/${APP_NAME}.dmg"
MANIFEST="${OUT}/latest.json"
rm -rf "$OUT"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

echo "==> Building ${APP_NAME} ${VERSION} for Apple silicon and Intel"
SLICES=()
for target in "${TARGETS[@]}"; do
  cargo "$TOOLCHAIN" build --release --locked -p runner --target "$target"
  SLICES+=("target/${target}/release/courly")
done
lipo -create "${SLICES[@]}" -output "$APP/Contents/MacOS/courly"
# One architecture per check: this lipo reads every name after
# -verify_arch past the first as another input file.
for arch in arm64 x86_64; do
  lipo "$APP/Contents/MacOS/courly" -verify_arch "$arch" ||
    die "the universal binary lacks the $arch architecture"
done

echo "==> Bundling"
ICONSET="${OUT}/AppIcon.iconset"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" assets/icon.png --out "${ICONSET}/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" assets/icon.png --out "${ICONSET}/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
rm -rf "$ICONSET"
cp LICENSE NOTICE "$APP/Contents/Resources/"
cp -R assets/macos/fr.lproj "$APP/Contents/Resources/"
cp LICENSES/Apache-2.0.txt "$APP/Contents/Resources/LICENSE-APACHE"
cargo about generate --manifest-path crates/runner/Cargo.toml --locked about.hbs \
  -o "$APP/Contents/Resources/THIRD-PARTY-LICENSES.html"
mkdir -p "$APP/Contents/Resources/fonts"
for font_dir in crates/mail-html/fonts/*/; do
  cp "${font_dir}OFL.txt" "$APP/Contents/Resources/fonts/$(basename "$font_dir")-OFL.txt"
done

cat >"$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDisplayName</key>
	<string>${APP_NAME}</string>
	<key>CFBundleExecutable</key>
	<string>courly</string>
	<key>CFBundleIconFile</key>
	<string>AppIcon</string>
	<key>CFBundleIdentifier</key>
	<string>${BUNDLE_ID}</string>
	<key>CFBundleName</key>
	<string>${APP_NAME}</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>${VERSION}</string>
	<key>CFBundleVersion</key>
	<string>${VERSION}</string>
	<key>CFBundleURLTypes</key>
	<array>
		<dict>
			<key>CFBundleURLName</key>
			<string>${BUNDLE_ID}.mailto</string>
			<key>CFBundleTypeRole</key>
			<string>Editor</string>
			<key>CFBundleURLSchemes</key>
			<array>
				<string>mailto</string>
			</array>
		</dict>
	</array>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.productivity</string>
	<key>LSMinimumSystemVersion</key>
	<string>13.0</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSContactsUsageDescription</key>
	<string>Courly suggests the people in your address book when you search or write mail.</string>
</dict>
</plist>
PLIST

echo "==> Signing with ${SIGN_IDENTITY}"
codesign --force --options runtime --timestamp \
  --entitlements assets/macos/Courly.entitlements --sign "$SIGN_IDENTITY" "$APP"
codesign --verify --strict --verbose=2 "$APP"

echo "==> Notarizing"
NOTARIZE_ZIP="${OUT}/notarize.zip"
ditto -c -k --keepParent "$APP" "$NOTARIZE_ZIP"
xcrun notarytool submit "$NOTARIZE_ZIP" \
  --key "$NOTARY_KEY" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER" \
  --wait --timeout 30m >"${OUT}/notarize.log"
grep -q "status: Accepted" "${OUT}/notarize.log" || {
  cat "${OUT}/notarize.log" >&2
  die "notarization was not accepted"
}
rm -f "$NOTARIZE_ZIP"
xcrun stapler staple "$APP"
spctl --assess --type execute --verbose=2 "$APP" 2>&1 | grep -q "Notarized Developer ID" ||
  die "Gatekeeper does not accept the notarized app"

echo "==> Building the installer disk image"
scripts/make-dmg.sh "$APP" "$DMG"
codesign --force --timestamp --sign "$SIGN_IDENTITY" "$DMG"
codesign --verify --verbose=2 "$DMG"
xcrun notarytool submit "$DMG" \
  --key "$NOTARY_KEY" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER" \
  --wait --timeout 30m >"${OUT}/notarize-dmg.log"
grep -q "status: Accepted" "${OUT}/notarize-dmg.log" || {
  cat "${OUT}/notarize-dmg.log" >&2
  die "notarization of the disk image was not accepted"
}
xcrun stapler staple "$DMG"
spctl --assess --type open --context context:primary-signature --verbose=2 "$DMG" 2>&1 |
  grep -q "Notarized Developer ID" || die "Gatekeeper does not accept the disk image"

echo "==> Packaging the update"
COPYFILE_DISABLE=1 tar -czf "$ARCHIVE" -C "$OUT" "${APP_NAME}.app"
npx --yes @tauri-apps/cli@2.12.4 signer sign \
  --private-key-path "$UPDATER_KEY" --password "" \
  --app-version "$VERSION" "$ARCHIVE" >/dev/null
[[ -s "${ARCHIVE}.sig" ]] || die "updater signature was not written"

python3 - "$MANIFEST" "$VERSION" "$NOTES" "$(cat "${ARCHIVE}.sig")" \
  "https://github.com/${REPO}/releases/download/${TAG}/${APP_NAME}.app.tar.gz" <<'PY'
import datetime, json, sys
path, version, notes, signature, url = sys.argv[1:]
manifest = {
    "version": version,
    "notes": notes,
    "pub_date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    # One universal archive serves both architectures.
    "platforms": {
        "darwin-aarch64": {"signature": signature, "url": url},
        "darwin-x86_64": {"signature": signature, "url": url},
    },
}
with open(path, "w") as handle:
    json.dump(manifest, handle, indent=2)
PY

echo "==> Publishing ${TAG}"
# The suite hub installs from this name and checks SHA256SUMS.txt.
LAUNCHER_DMG="${OUT}/courly-${VERSION}-macos-universal.dmg"
cp "$DMG" "$LAUNCHER_DMG"
SUMS="${OUT}/SHA256SUMS.txt"
HASH="$(shasum -a 256 "$LAUNCHER_DMG" | awk '{print $1}')"
printf '%s  courly-%s-macos-universal.dmg\n' "$HASH" "$VERSION" >"$SUMS"
gh release create "$TAG" "$DMG" "$LAUNCHER_DMG" "$SUMS" "$ARCHIVE" "${ARCHIVE}.sig" "$MANIFEST" \
  --repo "$REPO" --target "$COMMIT" --title "${APP_NAME} ${VERSION}" --notes "$NOTES" --latest

echo "==> Checking the published manifest"
for attempt in 1 2 3 4 5 6 7 8 9 10; do
  published="$(curl -fsSL -H "Cache-Control: no-cache" \
    "https://github.com/${REPO}/releases/latest/download/latest.json?ts=$(date +%s)" |
    python3 -c 'import json, sys; print(json.load(sys.stdin)["version"])' || true)"
  if [[ "$published" == "$VERSION" ]]; then
    echo "Published ${APP_NAME} ${VERSION}: installed copies will offer the update."
    exit 0
  fi
  echo "latest.json still reports '${published}', retrying (${attempt}/10)"
  sleep 15
done
die "latest.json does not report ${VERSION} after publishing"
