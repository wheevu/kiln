#!/bin/sh
set -eu
TARGET="$1"
SEED="$2"
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
echo "[showcase] target=$TARGET seed=$SEED root=$ROOT"
for dep in norn weir loki fenrir; do
  if [ -d "$ROOT/../$dep/.git" ]; then
    sha=$(git -C "$ROOT/../$dep" rev-parse --short HEAD 2>/dev/null || echo "unknown")
    echo "[showcase] dep $dep sha=$sha"
  fi
done
case "$TARGET" in
  norn) echo "norn: header-only check"; ls "$ROOT/../norn/include/norn" >/dev/null ;;
  weir) echo "weir: durable gateway check"; ls "$ROOT/../weir/include" >/dev/null 2>&1 || ls "$ROOT/../weir" >/dev/null ;;
  loki) echo "loki: fault proxy check"; ls "$ROOT/../loki/include/loki" >/dev/null ;;
  fenrir) echo "fenrir: search harness check"; ls "$ROOT/../fenrir/crates" >/dev/null ;;
esac
echo "[showcase] $TARGET seed $SEED ok"
printf '{"target":"%s","seed":%s,"ok":true}\n' "$TARGET" "$SEED"
