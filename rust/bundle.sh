#!/bin/zsh
# 打包 Rust 版。默认打开发版“截图 Dev.app”（独立包名、⌃⌥6–9），加 --release 打正式版“截图.app”。
set -e
cd "$(dirname "$0")"

if [[ "$1" == "--release" ]]; then
  NAME="截图"; ID="com.fuyingdi.jietu"
else
  NAME="截图 Dev"; ID="com.fuyingdi.jietu.dev"
fi
APP="../build/rust/$NAME.app"

cargo build --release
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/jietu "$APP/Contents/MacOS/Jietu"
sed -e "s/<string>com.fuyingdi.jietu<\/string>/<string>$ID<\/string>/" \
    -e "s/<string>截图<\/string>/<string>$NAME<\/string>/g" \
    ../Resources/Info.plist > "$APP/Contents/Info.plist"
cp ../Resources/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"

IDENTITY=$(security find-identity -v -p codesigning | awk '/Apple Development|Developer ID/ {print $2; exit}')
codesign --force --sign "${IDENTITY:--}" --identifier "$ID" "$APP"
du -sh "$APP"
