#!/usr/bin/env bash
# Batch pack: renders + validate + compare + contact sheet. Usage: make-pack.sh [outdir]
set -euo pipefail
OUT="${1:-pack}"
prismforge batch --all --resolution 1280x720 --quality standard \
  --seed 82931 --output "$OUT" --overwrite
prismforge validate --input "$OUT"
prismforge compare --input "$OUT" --threshold 0.90
prismforge contact-sheet --input "$OUT" --columns 5 --html
echo "pack ready: $OUT"
