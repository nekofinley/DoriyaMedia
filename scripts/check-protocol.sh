#!/usr/bin/env bash
# check-protocol.ps1 的跨平台等价物（Linux/macOS CI 用）。
# 两者都只是：跑校验器自测，再用仓库根目录校验 schema/OpenAPI fixture。
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
helper_dir="$repo_root/scripts/protocolcheck"

if [[ ! -f "$helper_dir/go.mod" ]]; then
  echo "protocol checker module not found at $helper_dir" >&2
  exit 1
fi
if ! command -v go >/dev/null 2>&1; then
  echo "Go is required to run the protocol checker." >&2
  exit 1
fi

cd "$helper_dir"
go test -mod=readonly -count=1 ./...
go run -mod=readonly . -root "$repo_root"
