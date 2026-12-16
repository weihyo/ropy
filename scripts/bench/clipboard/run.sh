#!/usr/bin/env bash
# Do not forward a host display to the destructive benchmark.
set -euo pipefail
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET
cd "$(dirname "$0")"
export CLIPKIT_BENCH_DESKTOP=private-xvfb
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo build --release --locked
if [[ $# -eq 0 ]]; then set -- clipkit arboard clipboard-rs; fi
for lib in "$@"; do
	for case in text:31 bulk:7 png:7 watch:1; do
		if [[ "$lib" == arboard && "$case" == watch:* ]]; then continue; fi
		echo "Checking $lib $case"
		timeout 60 xvfb-run -a -s '-screen 0 1280x960x24 -nolisten tcp -noreset' \
			"$CARGO_TARGET_DIR/release/clipboard-bench" "$lib" "${case%:*}" "${case#*:}"
	done
done
