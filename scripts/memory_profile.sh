#!/bin/bash
# Memory profiling script for ropy
# Usage:
#   1. Start ropy normally (e.g., open the app)
#   2. Run: bash scripts/memory_profile.sh [PID]
#
# This script uses macOS built-in tools (vmmap, heap) to analyze memory usage.

set -euo pipefail

if [[ $# -gt 1 ]]; then
	echo "Usage: $0 [PID]" >&2
	exit 2
fi

if [[ $# -eq 1 ]]; then
	PID="$1"
	if [[ ! "$PID" =~ ^[0-9]+$ ]]; then
		echo "Error: invalid PID '$PID'. Expected a numeric process ID." >&2
		exit 2
	fi
else
	PIDS="$(pgrep -x ropy 2>/dev/null || true)"
	if [[ -z "$PIDS" ]]; then
		echo "ropy is not running. Please start ropy first, then run this script."
		echo ""
		echo "Tip: You can start ropy with:"
		echo "  open target/release/ropy   # or double-click the binary"
		exit 1
	fi
	pid_count="$(printf '%s\n' "$PIDS" | wc -l | tr -d '[:space:]')"
	if [[ "$pid_count" -gt 1 ]]; then
		echo "Error: multiple ropy processes found:" >&2
		printf '%s\n' "$PIDS" >&2
		echo "Pass a specific PID: $0 <PID>" >&2
		exit 1
	fi
	PID="$PIDS"
fi

for tool in ps vmmap heap; do
	if ! command -v "$tool" >/dev/null 2>&1; then
		echo "Error: required macOS profiling tool '$tool' not found in PATH." >&2
		exit 1
	fi
done

echo "=== Ropy Memory Profile (PID: $PID) ==="
echo ""

OUTPUT_DIR="target/memory_profile_$(date +%Y%m%d_%H%M%S)"
mkdir -p "$OUTPUT_DIR"

# 1. Basic process info
echo "--- Basic Process Info ---"
ps -o pid,rss,vsz,pcpu,pmem,command -p "$PID"
echo ""

# 2. vmmap summary - shows virtual memory regions
echo "--- vmmap Summary ---"
echo "(Full output saved to $OUTPUT_DIR/vmmap.txt)"
vmmap --summary "$PID" >"$OUTPUT_DIR/vmmap_summary.txt"
cat "$OUTPUT_DIR/vmmap_summary.txt"
vmmap "$PID" >"$OUTPUT_DIR/vmmap.txt"
echo ""

# 3. heap analysis - shows heap allocations by type
echo "--- Heap Summary ---"
echo "(Full output saved to $OUTPUT_DIR/heap.txt)"
heap "$PID" >"$OUTPUT_DIR/heap.txt"
head -50 "$OUTPUT_DIR/heap.txt" | tee "$OUTPUT_DIR/heap_summary.txt"
echo ""

# 4. malloc history (top allocations)
echo "--- Malloc Zones ---"
heap --addresses=all "$PID" >"$OUTPUT_DIR/heap_addresses_full.txt"
tail -20 "$OUTPUT_DIR/heap_addresses_full.txt" | tee "$OUTPUT_DIR/heap_addresses.txt"
echo ""

echo "=== Full reports saved to $OUTPUT_DIR/ ==="
echo ""
echo "Key files:"
echo "  $OUTPUT_DIR/vmmap_summary.txt  - Virtual memory region summary"
echo "  $OUTPUT_DIR/vmmap.txt          - Detailed virtual memory map"
echo "  $OUTPUT_DIR/heap_summary.txt   - Heap allocation summary"
echo "  $OUTPUT_DIR/heap.txt           - Full heap analysis"
