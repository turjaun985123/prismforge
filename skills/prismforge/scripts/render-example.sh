#!/usr/bin/env bash
# Render a PrismScript program with checks. Usage: render-example.sh file.pf [out.png]
set -euo pipefail
PF="${1:?usage: render-example.sh file.pf [out.png]}"
OUT="${2:-${PF%.pf}.png}"
prismforge check "$PF"
prismforge lint "$PF" || true
prismforge run "$PF" -o "$OUT" --overwrite
echo "rendered: $OUT"
