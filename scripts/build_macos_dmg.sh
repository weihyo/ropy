#!/usr/bin/env bash
set -euo pipefail

usage() {
	echo "Usage: $0 [--binary-path <path>] [--output-dir <dir>] <apple-darwin-target>" >&2
	exit 2
}

binary_path=""
output_dir="target/distrib"
bundle_target=""

while [[ $# -gt 0 ]]; do
	case "$1" in
	--binary-path)
		[[ $# -ge 2 ]] || usage
		binary_path="$2"
		shift 2
		;;
	--output-dir)
		[[ $# -ge 2 ]] || usage
		output_dir="$2"
		shift 2
		;;
	-h | --help)
		usage
		;;
	-*)
		echo "Unknown option: $1" >&2
		usage
		;;
	*)
		[[ -z "$bundle_target" ]] || usage
		bundle_target="$1"
		shift
		;;
	esac
done

[[ -n "$bundle_target" ]] || usage

case "$bundle_target" in
aarch64-apple-darwin | x86_64-apple-darwin) ;;
*)
	echo "Unsupported macOS target: $bundle_target" >&2
	exit 2
	;;
esac

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

logo_svg="assets/logo.svg"
if [[ ! -f "$logo_svg" ]]; then
	echo "Missing vector logo: $logo_svg" >&2
	exit 1
fi

icon_stage_dir=""
stage_dir=""
archive_stage_dir=""
cleanup() {
	if [[ -n "$icon_stage_dir" ]]; then
		rm -rf "$icon_stage_dir"
	fi
	if [[ -n "$stage_dir" ]]; then
		rm -rf "$stage_dir"
	fi
	if [[ -n "$archive_stage_dir" ]]; then
		rm -rf "$archive_stage_dir"
	fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

compile_macos_icon() {
	local source_svg="$1"
	local out_dir="$2"
	python3 "$script_dir/build_macos_icon.py" \
		--source "$source_svg" \
		--output-dir "$out_dir"
}

if [[ -z "$binary_path" ]]; then
	cargo build --locked --package ropy --release --target "$bundle_target"
fi

icon_stage_dir="$(mktemp -d)"
compile_macos_icon "$logo_svg" "$icon_stage_dir"
mkdir -p target/bundle
cp "$icon_stage_dir/Ropy.icns" "target/bundle/Ropy.icns"

# Match cargo-bundle's source directory, including Cargo config and environment overrides.
target_dir="$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.target_directory')"
if [[ -z "$binary_path" ]]; then
	binary_path="$target_dir/$bundle_target/release/ropy"
fi
if [[ ! -f "$binary_path" || ! -s "$binary_path" ]]; then
	echo "Missing or empty release executable: $binary_path" >&2
	exit 1
fi

# cargo-bundle 0.12 skips its internal (unlocked) build when given --binary-path.
cargo bundle --package ropy --release --target "$bundle_target" --format osx \
	--binary-path "$binary_path"
app="$target_dir/$bundle_target/release/bundle/osx/Ropy.app"
if [[ ! -d "$app" ]]; then
	echo "cargo-bundle did not produce $app" >&2
	exit 1
fi
mkdir -p "$app/Contents/Resources"
cp "$icon_stage_dir/Assets.car" "$app/Contents/Resources/Assets.car"

mkdir -p "$output_dir"
stage_dir="$(mktemp -d)"
cp -R "$app" "$stage_dir/"
ln -s /Applications "$stage_dir/Applications"
hdiutil create -volname "Ropy" -srcfolder "$stage_dir" -ov -format UDZO \
	"$output_dir/ropy-$bundle_target.dmg"

# Preserve the complete application for in-app updates, independently of the
# standalone binary archive.
archive="$output_dir/ropy-$bundle_target-app.tar.xz"
archive_stage_dir="$(mktemp -d "$output_dir/.archive.XXXXXX")"
staged_archive="$archive_stage_dir/${archive##*/}"
# Use explicit single-threaded XZ level 9 without inheriting machine-specific compressor options.
COPYFILE_DISABLE=1 tar -cf - -C "$(dirname "$app")" Ropy.app |
	XZ_OPT='' XZ_DEFAULTS='' xz -9 -T1 >"$staged_archive"
mv -f "$staged_archive" "$archive"
(cd "$output_dir" && shasum -a 256 "${archive##*/}" >"${archive##*/}.sha256")
