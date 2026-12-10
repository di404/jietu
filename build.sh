#!/bin/zsh
# 构建并打包 截图.app（输出到 build/截图.app）
set -e
cd "$(dirname "$0")"

swift build -c release
BIN=.build/release/Jietu
APP="build/截图.app"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/Jietu"
strip -x "$APP/Contents/MacOS/Jietu"
cp Resources/Info.plist "$APP/Contents/Info.plist"

cp Resources/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"

# 用固定证书签名，重新构建后屏幕录制权限不会失效；没有证书时退回临时签名
IDENTITY=$(security find-identity -v -p codesigning | awk '/Apple Development|Developer ID/ {print $2; exit}')
codesign --force --sign "${IDENTITY:--}" --identifier com.fuyingdi.jietu "$APP"

du -sh "$APP"

# 旧版本还在运行时换成刚打包的新版本，免得继续用旧代码
if pgrep -f "$APP/Contents/MacOS/Jietu" >/dev/null; then
  pkill -f "$APP/Contents/MacOS/Jietu"
  sleep 0.5
  open "$APP"
fi
