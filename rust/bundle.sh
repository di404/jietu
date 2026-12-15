#!/bin/zsh
# 打包 Rust 版。默认打开发版“截图 Dev.app”（独立包名、⌃⌥6–9），加 --release 打正式版“截图.app”。
# 加 --install 打正式版并更新“应用程序”文件夹里的那份；正在运行的旧版会退出，换好后重新打开。
set -e
cd "$(dirname "$0")"

if [[ "$1" == "--release" || "$1" == "--install" ]]; then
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

# 优先用发布证书（scripts/make_signing_cert.sh 生成），和 GitHub 上的安装包签名一致，
# 软件内更新后屏幕录制授权才会保留。没有时用开发证书，再没有就临时签名。
IDENTITY=$(security find-identity -p codesigning | awk '/"Jietu Release"/ {print $2; exit}')
[[ -n "$IDENTITY" ]] ||
  IDENTITY=$(security find-identity -v -p codesigning | awk '/Apple Development|Developer ID/ {print $2; exit}')
codesign --force --sign "${IDENTITY:--}" --identifier "$ID" "$APP"
du -sh "$APP"

if [[ "$1" == "--install" ]]; then
  DEST="/Applications/$NAME.app"
  BIN="$DEST/Contents/MacOS/Jietu"
  # 先完整复制到同一磁盘的临时位置，复制成功后再替换，避免中途失败时丢掉旧版
  STAGE="/Applications/.$NAME.app.new"
  rm -rf "$STAGE"
  ditto "$APP" "$STAGE"
  codesign --verify --strict "$STAGE"

  RUNNING=0
  if pgrep -f "^$BIN" >/dev/null; then
    RUNNING=1
    pkill -f "^$BIN"
    for _ in {1..50}; do
      pgrep -f "^$BIN" >/dev/null || break
      sleep 0.1
    done
    if pgrep -f "^$BIN" >/dev/null; then
      rm -rf "$STAGE"
      echo "旧版没有退出，请手动退出后再更新。" >&2
      exit 1
    fi
  fi

  rm -rf "$DEST"
  mv "$STAGE" "$DEST"
  # 只保留安装好的那份，免得聚焦搜索里出现两个同名应用
  rm -rf "$APP"
  echo "已安装到 $DEST"
  if (( RUNNING )); then open "$DEST"; fi
fi
