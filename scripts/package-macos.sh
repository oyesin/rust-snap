#!/bin/bash
set -euo pipefail

cd -P "$(dirname "$0")/.."
[[ $(uname -s) == Darwin ]] || { echo "需要 macOS" >&2; exit 1; }
if [[ -L dist || -L dist/RustSnap.app ]]; then
    echo "拒绝通过符号链接写入 dist 或 RustSnap.app" >&2
    exit 1
fi
mkdir -p dist
export MACOSX_DEPLOYMENT_TARGET=14.0
cargo build --locked --release --bin rustsnap-gui --target-dir target
version=$(cargo pkgid | awk -F'[@#]' '{print $NF}')
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "无效版本 $version" >&2; exit 1; }

# 只清理 dist 内本次创建的临时目录，签名验证成功后才替换旧包。
stage=$(mktemp -d dist/.package.XXXXXXXX)
trap 'rm -rf "$stage"' EXIT
app="$stage/RustSnap.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
./scripts/build-icons.sh
install -m 644 dist/RustSnap.icns "$app/Contents/Resources/RustSnap.icns"
install -m 755 target/release/rustsnap-gui "$app/Contents/MacOS/RustSnap"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleName</key><string>RustSnap</string>
    <key>CFBundleIconFile</key><string>RustSnap.icns</string>
    <key>CFBundleExecutable</key><string>RustSnap</string>
    <key>CFBundleIdentifier</key><string>com.rustsnap.RustSnap</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
    <key>LSUIElement</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign "${RUSTSNAP_SIGNING_IDENTITY--}" --timestamp=none "$app"
codesign --verify --strict --verbose=2 "$app"

if [[ -e dist/RustSnap.app ]]; then
    mv dist/RustSnap.app "$stage/previous.app"
fi
if ! mv "$app" dist/RustSnap.app; then
    if [[ -e "$stage/previous.app" ]]; then
        trap - EXIT
        mv "$stage/previous.app" dist/RustSnap.app
    fi
    exit 1
fi
echo "已生成 $PWD/dist/RustSnap.app"
