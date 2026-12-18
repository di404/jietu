#!/bin/zsh
# 提交后自动更新本机“应用程序”里的截图.app。由 .git/hooks/post-commit 调用，在后台运行。
# 只在 main 分支、而且这次提交改了应用代码时才装；装的是刚提交的版本，工作区里没提交的改动不会进去。
# 第一次使用：scripts/auto_install.sh --setup（写入 post-commit 钩子）；--force 不管这次提交改了什么，直接装当前提交
set -e
REPO=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)

if [[ "$1" == "--setup" ]]; then
  HOOK="$(git -C "$REPO" rev-parse --git-common-dir)/hooks/post-commit"
  print -r -- '#!/bin/sh
nohup "$(git rev-parse --show-toplevel)/scripts/auto_install.sh" >/dev/null 2>&1 &' > "$HOOK"
  chmod +x "$HOOK"
  echo "已写入 $HOOK"
  exit 0
fi

[[ "$(git -C "$REPO" branch --show-current)" == "main" ]] || exit 0
[[ "$1" == "--force" ]] ||
  git -C "$REPO" diff-tree --no-commit-id --name-only -r HEAD | grep -qE '^(rust/(src|assets)/|rust/Cargo\.|rust/bundle\.sh|Resources/)' ||
  exit 0

CACHE="$HOME/Library/Caches/jietu-auto-install"
LOG="$HOME/Library/Logs/jietu-auto-install.log"
mkdir -p "$CACHE" "${LOG:h}"
# 连续提交时只让一个在跑；后一个等前一个装完，再装最新的提交
LOCK="$CACHE/lock"
until mkdir "$LOCK" 2>/dev/null; do sleep 2; done
trap 'rmdir "$LOCK"' EXIT

REV=$(git -C "$REPO" rev-parse --short HEAD)
{
  echo "==== $(date '+%F %T') 安装 $REV"
  rm -rf "$CACHE/src"
  mkdir -p "$CACHE/src" "$CACHE/target"
  git -C "$REPO" archive HEAD | tar -x -C "$CACHE/src"
  # 编译缓存单独放，不和开发时的 target 互相覆盖
  ln -s "$CACHE/target" "$CACHE/src/rust/target"
  if "$CACHE/src/rust/bundle.sh" --install; then
    echo "完成"
  else
    echo "失败"
    osascript -e "display notification \"提交 $REV 没有装上，详情见 ~/Library/Logs/jietu-auto-install.log\" with title \"截图自动更新失败\""
  fi
} >>"$LOG" 2>&1
