#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
	echo "Usage: $0 <apple-darwin-target>" >&2
	exit 2
fi

bundle_target="$1"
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
	local output_dir="$2"
	python3 "$script_dir/build_macos_icon.py" \
		--source "$source_svg" \
		--output-dir "$output_dir"
}

cargo build --locked --package ropy --release --target "$bundle_target"

icon_stage_dir="$(mktemp -d)"
compile_macos_icon "$logo_svg" "$icon_stage_dir"
mkdir -p target/bundle
cp "$icon_stage_dir/Ropy.icns" "target/bundle/Ropy.icns"

# Match cargo-bundle's source directory, including Cargo config and environment overrides.
target_dir="$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.target_directory')"
# cargo-bundle 0.12 skips its internal (unlocked) build when given --binary-path.
cargo bundle --package ropy --release --target "$bundle_target" --format osx \
	--binary-path "$target_dir/$bundle_target/release/ropy"
app="$target_dir/$bundle_target/release/bundle/osx/Ropy.app"
if [[ ! -d "$app" ]]; then
	echo "cargo-bundle did not produce $app" >&2
	exit 1
fi
mkdir -p "$app/Contents/Resources"
cp "$icon_stage_dir/Assets.car" "$app/Contents/Resources/Assets.car"

mkdir -p target/distrib
stage_dir="$(mktemp -d)"
cp -R "$app" "$stage_dir/"
ln -s /Applications "$stage_dir/Applications"
hdiutil create -volname "Ropy" -srcfolder "$stage_dir" -ov -format UDZO \
	"target/distrib/ropy-$bundle_target.dmg"

# Preserve the complete application for in-app updates, independently of the
# binary-only cargo-dist archives used by standalone installations.
archive="target/distrib/ropy-$bundle_target-app.tar.xz"
archive_stage_dir="$(mktemp -d "target/distrib/.archive.XXXXXX")"
staged_archive="$archive_stage_dir/${archive##*/}"
# Match cargo-dist's XZ level without inheriting machine-specific compressor options.
# Keep one compression thread to bound release-runner memory use.
COPYFILE_DISABLE=1 tar -cf - -C "$(dirname "$app")" Ropy.app |
	XZ_OPT='' XZ_DEFAULTS='' xz -9 -T1 >"$staged_archive"
mv -f "$staged_archive" "$archive"
(cd target/distrib && shasum -a 256 "${archive##*/}" >"${archive##*/}.sha256")
