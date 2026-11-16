#!/usr/bin/env bash
# Runs a cargo command, retrying only when rustc fails with the transient
# "only metadata stub found" error (seen on this machine when on-access
# antivirus scanning briefly blocks reads of the standard library files).
# Any other failure is reported immediately.
# Usage: scripts/cargo-retry.sh build --release -p tailpane
export PATH="$HOME/.cargo/bin:$PATH"
tries=${CARGO_RETRIES:-25}
for i in $(seq 1 "$tries"); do
  out=$(cargo "$@" 2>&1)
  rc=$?
  if [ $rc -eq 0 ]; then
    echo "$out" | tail -n "${TAIL_LINES:-40}"
    exit 0
  fi
  if echo "$out" | grep -q "only metadata stub found"; then
    echo "[cargo-retry] transient std metadata error, retry $i/$tries" >&2
    continue
  fi
  echo "$out" | tail -n "${FAIL_LINES:-120}"
  exit $rc
done
echo "[cargo-retry] giving up after $tries attempts" >&2
exit 1
