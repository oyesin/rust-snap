#!/bin/bash
set -euo pipefail
cd -P "$(dirname "$0")/.."

fail() { echo "$*" >&2; exit 1; }
[[ $(uname -s) == Darwin ]] || fail "需要 macOS"
identity=${RUSTSNAP_SIGNING_IDENTITY-RustSnap Code Signing}
[[ $identity == "RustSnap Code Signing" || $identity =~ ^[[:xdigit:]]{40}$ ]] ||
    fail "DMG 需要 RustSnap Code Signing 或完整的 40 位签名指纹"
version=$(cargo pkgid --locked | awk -F'[@#]' '{print $NF}')
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "无效版本 $version"

[[ ! -L dist ]] || fail "拒绝通过符号链接写入 dist"
mkdir -p dist
work=$(mktemp -d "$PWD/dist/.dmg.XXXXXXXX")
mount="$work/mount"
cleanup() {
    if [[ -d $mount ]] && ! rmdir "$mount" 2>/dev/null; then
        hdiutil detach "$mount" || fail "卸载失败，保留临时目录 $work"
    fi
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 1' INT TERM HUP

# 隔离旧脚本的 dist 输出，避免替换现有应用或图标。
build="$work/build"
mkdir "$build"
cp -R Cargo.toml Cargo.lock src assets scripts "$build/"
RUSTSNAP_SIGNING_IDENTITY="$identity" "$build/scripts/package-macos.sh"
app="$build/dist/RustSnap.app"
binary=Contents/MacOS/RustSnap
arch=$(lipo -archs "$app/$binary")
case "$arch" in
    arm64|x86_64) ;;
    "arm64 x86_64"|"x86_64 arm64") arch=universal2 ;;
    *) fail "未知架构 $arch" ;;
esac
name="RustSnap-v$version-macos-$arch.dmg"
for file in "dist/$name" "dist/$name.sha256"; do
    [[ ! -e $file && ! -L $file ]] || fail "拒绝覆盖 $file"
done

mkdir "$work/root" "$mount"
ditto "$app" "$work/root/RustSnap.app"
ln -s /Applications "$work/root/Applications"
image="$work/$name"
hdiutil create -volname RustSnap -fs HFS+ -format UDZO -srcfolder "$work/root" "$image"
hdiutil verify "$image"
hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$image"

mounted="$mount/RustSnap.app"
[[ $(readlink "$mount/Applications") == /Applications ]] || fail "Applications 链接错误"
codesign --verify --strict --verbose=2 -R='identifier "com.rustsnap.RustSnap" and certificate leaf[subject.CN] = "RustSnap Code Signing"' "$mounted"
# Mach-O 内含签名，逐字节比较也能发现重新签名。
cmp "$app/$binary" "$mounted/$binary"
check_field() {
    local value
    value=$(plutil -extract "$1" raw "$mounted/Contents/Info.plist")
    [[ $value == "$2" ]] || fail "$1 不匹配：$value"
    echo "$1 = $value"
}
check_field CFBundleIdentifier com.rustsnap.RustSnap
check_field CFBundleShortVersionString "$version"
check_field CFBundleVersion "$version"
[[ $(lipo -archs "$mounted/$binary") == "$(lipo -archs "$app/$binary")" ]] || fail "架构不匹配"
echo "架构：$arch"
hdiutil detach "$mount"
[[ ! -d $mount ]] || rmdir "$mount"

# 在同一文件系统上用 link 发布，目标在检查后出现时也不会被覆盖。
(cd "$work" && shasum -a 256 "$name" > "$name.sha256" && shasum -a 256 -c "$name.sha256")
link "$image" "dist/$name"
if ! link "$image.sha256" "dist/$name.sha256"; then
    [[ ! "dist/$name" -ef "$image" ]] || unlink "dist/$name"
    fail "无法发布 SHA-256 校验文件"
fi
echo "已生成 dist/$name 和 dist/$name.sha256"
