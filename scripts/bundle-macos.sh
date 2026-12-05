#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_NAME="MacLive"
BUNDLE_ID="com.iarchean.maclive"
VERSION="1.0.0"
BUILD_PROFILE="${1:-release}"

if [ "$BUILD_PROFILE" = "debug" ]; then
  CARGO_FLAGS=""
  BIN_PATH="$ROOT_DIR/target/debug/maclive-app"
else
  CARGO_FLAGS="--release"
  BIN_PATH="$ROOT_DIR/target/release/maclive-app"
fi

echo "==> Building MacLive ($BUILD_PROFILE)..."
cd "$ROOT_DIR"
cargo build --offline -p maclive-app --bin maclive-app $CARGO_FLAGS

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

# Copy built-in official plugins
for p in bilibili twitch youtube douyu douyin; do
  if [ -d "$ROOT_DIR/plugins/$p" ]; then
    cp -R "$ROOT_DIR/plugins/$p" "$RESOURCES/plugins/$p"
  fi
done
cp "$ROOT_DIR/plugins/registry.json" "$RESOURCES/plugins/registry.json"

# Bundle libmpv.2.dylib (prefer Homebrew, fallback to IINA.app)
if [ -f "/opt/homebrew/lib/libmpv.2.dylib" ]; then
  echo "==> Bundling libmpv from Homebrew..."
  cp -L "/opt/homebrew/lib/libmpv.2.dylib" "$FRAMEWORKS/libmpv.2.dylib"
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
  <string>1</string>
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

# Ad-hoc sign so macOS Gatekeeper allows local launch cleanly
if command -v codesign >/dev/null 2>&1; then
  echo "==> Ad-hoc signing $APP_DIR..."
  codesign --force --deep --sign - "$APP_DIR" || true
fi

echo "==> Done! App bundle created at: $APP_DIR"
