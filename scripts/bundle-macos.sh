#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_NAME="MacLive"
BUNDLE_ID="com.iarchean.maclive"
CARGO_VERSION="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$ROOT_DIR/Cargo.toml" | head -n 1)"
RAW_VERSION="${MACLIVE_VERSION:-${CARGO_VERSION:-0.1.0}}"
VERSION="${RAW_VERSION#v}"
BUILD_PROFILE="${1:-release}"
CARGO_OFFLINE="${CARGO_OFFLINE:---offline}"
BUILD_DMG="${MACLIVE_BUILD_DMG:-0}"
SIGN_IDENTITY="${MACOS_CODESIGN_IDENTITY:--}"

if [ "$BUILD_PROFILE" = "debug" ]; then
  CARGO_FLAGS=""
  BIN_PATH="$ROOT_DIR/target/debug/maclive-app"
else
  CARGO_FLAGS="--release"
  BIN_PATH="$ROOT_DIR/target/release/maclive-app"
fi

echo "==> Building MacLive v${VERSION} ($BUILD_PROFILE)..."
cd "$ROOT_DIR"
# shellcheck disable=SC2086
cargo build $CARGO_OFFLINE -p maclive-app --bin maclive-app $CARGO_FLAGS

APP_DIR="$ROOT_DIR/dist/${APP_NAME}.app"
CONTENTS="$APP_DIR/Contents"
MACOS_DIR="$CONTENTS/MacOS"
FRAMEWORKS="$CONTENTS/Frameworks"
RESOURCES="$CONTENTS/Resources"

rm -rf "$APP_DIR"
mkdir -p "$MACOS_DIR" "$FRAMEWORKS" "$RESOURCES/plugins"

cp "$BIN_PATH" "$MACOS_DIR/$APP_NAME"
chmod +x "$MACOS_DIR/$APP_NAME"

# Build & bundle Apple Silicon Vision ANE helper for AI Highlight detection
if [ -f "$ROOT_DIR/tools/maclive-vision/main.swift" ] && command -v swiftc >/dev/null 2>&1; then
  echo "==> Building Apple Silicon Vision ANE helper (maclive-vision)..."
  swiftc -O -module-cache-path /tmp/swift-module-cache \
    "$ROOT_DIR/tools/maclive-vision/main.swift" \
    -o "$MACOS_DIR/maclive-vision" \
    -framework Vision -framework CoreGraphics -framework ImageIO -framework Foundation
  chmod +x "$MACOS_DIR/maclive-vision"
fi

# Auto-discover and copy all plugins containing manifest.json
for pdir in "$ROOT_DIR/plugins"/*; do
  if [ -d "$pdir" ] && [ -f "$pdir/manifest.json" ]; then
    cp -R "$pdir" "$RESOURCES/plugins/$(basename "$pdir")"
  fi
done
if [ -f "$ROOT_DIR/plugins/registry.json" ]; then
  cp "$ROOT_DIR/plugins/registry.json" "$RESOURCES/plugins/registry.json"
fi

# Bundle libmpv.2.dylib + all transitive dependencies so MacLive.app is 100% self-contained
if [ -f "/opt/homebrew/lib/libmpv.2.dylib" ]; then
  echo "==> Bundling self-contained libmpv from Homebrew..."
  TMP_MPV="$ROOT_DIR/dist/.libmpv.2.dylib"
  cp -L "/opt/homebrew/lib/libmpv.2.dylib" "$TMP_MPV"
  chmod u+w "$TMP_MPV"
  if command -v dylibbundler >/dev/null 2>&1; then
    # Note: `-od` recreates the destination dir, so stage libmpv outside `$FRAMEWORKS` first.
    dylibbundler -od -b \
      -x "$TMP_MPV" \
      -d "$FRAMEWORKS" \
      -p "@executable_path/../Frameworks/"
  fi
  mv "$TMP_MPV" "$FRAMEWORKS/libmpv.2.dylib"
  install_name_tool -id "@executable_path/../Frameworks/libmpv.2.dylib" "$FRAMEWORKS/libmpv.2.dylib" || true
elif [ -d "/Applications/IINA.app/Contents/Frameworks" ] && [ -f "/Applications/IINA.app/Contents/Frameworks/libmpv.2.dylib" ]; then
  echo "==> Bundling libmpv & runtime dylibs from IINA.app..."
  cp -R /Applications/IINA.app/Contents/Frameworks/*.dylib "$FRAMEWORKS/"
else
  echo "WARNING: libmpv.2.dylib not found in Homebrew or IINA.app; app will rely on runtime lookup."
fi

# Generate Info.plist
cat > "$CONTENTS/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>zh_CN</string>
  <key>CFBundleExecutable</key>
  <string>${APP_NAME}</string>
  <key>CFBundleIdentifier</key>
  <string>${BUNDLE_ID}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>${APP_NAME}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleURLName</key>
      <string>com.iarchean.maclive.url</string>
      <key>CFBundleURLSchemes</key>
      <array>
        <string>maclive</string>
      </array>
    </dict>
  </array>
  <key>NSAppTransportSecurity</key>
  <dict>
    <key>NSAllowsArbitraryLoads</key>
    <true/>
  </dict>
</dict>
</plist>
EOF

# Sign Frameworks dylibs individually first, then deep-sign the .app bundle
if command -v codesign >/dev/null 2>&1; then
  echo "==> Signing $APP_DIR (identity: ${SIGN_IDENTITY})..."
  for dylib in "$FRAMEWORKS"/*.dylib; do
    [ -f "$dylib" ] || continue
    chmod u+w "$dylib" || true
    codesign --force --sign "$SIGN_IDENTITY" "$dylib" || true
  done
  codesign --force --deep --sign "$SIGN_IDENTITY" "$APP_DIR" || true
fi

echo "==> App bundle created at: $APP_DIR"

if [ "$BUILD_DMG" = "1" ]; then
  ARCH="$(uname -m)"
  DMG_NAME="${APP_NAME}-${VERSION}-${ARCH}.dmg"
  DMG_PATH="$ROOT_DIR/dist/${DMG_NAME}"
  STAGE_DIR="$ROOT_DIR/dist/.dmg-stage"
  rm -rf "$STAGE_DIR" "$DMG_PATH" "${DMG_PATH}.sha256"
  mkdir -p "$STAGE_DIR"
  cp -R "$APP_DIR" "$STAGE_DIR/${APP_NAME}.app"
  ln -s /Applications "$STAGE_DIR/Applications"

  echo "==> Packaging DMG: $DMG_PATH..."
  hdiutil create \
    -volname "${APP_NAME} ${VERSION}" \
    -srcfolder "$STAGE_DIR" \
    -ov \
    -format UDZO \
    -imagekey zlib-level=9 \
    "$DMG_PATH"
  rm -rf "$STAGE_DIR"

  (cd "$ROOT_DIR/dist" && shasum -a 256 "$DMG_NAME" > "${DMG_NAME}.sha256")
  echo "==> DMG ready: $DMG_PATH"
  cat "${DMG_PATH}.sha256"
fi
