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

render_macos_icns() {
	local source_svg="$1"
	local output_icns="$2"
	icon_stage_dir="$(mktemp -d)"
	local iconset_dir="$icon_stage_dir/Ropy.iconset"
	mkdir -p "$(dirname "$output_icns")" "$iconset_dir"
	swift - "$source_svg" "$iconset_dir" <<'SWIFT'
import AppKit

let args = CommandLine.arguments
let svgURL = URL(fileURLWithPath: args[1])
let outDir = args[2]
guard let img = NSImage(contentsOf: svgURL) else {
    fputs("Failed to load SVG: \(svgURL.path)\n", stderr)
    exit(1)
}
let entries: [(String, Int)] = [
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
    ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512),
    ("icon_512x512@2x.png", 1024),
]
for (name, size) in entries {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil,
        pixelsWide: size,
        pixelsHigh: size,
        bitsPerSample: 8,
        samplesPerPixel: 4,
        hasAlpha: true,
        isPlanar: false,
        colorSpaceName: .calibratedRGB,
        bytesPerRow: 0,
        bitsPerPixel: 0
    )!
    rep.size = NSSize(width: size, height: size)
    NSGraphicsContext.saveGraphicsState()
    let ctx = NSGraphicsContext(bitmapImageRep: rep)!
    ctx.imageInterpolation = .high
    NSGraphicsContext.current = ctx
    NSColor.clear.set()
    NSRect(x: 0, y: 0, width: size, height: size).fill()
    img.draw(in: NSRect(x: 0, y: 0, width: size, height: size))
    NSGraphicsContext.restoreGraphicsState()
    let data = rep.representation(using: .png, properties: [:])!
    try data.write(to: URL(fileURLWithPath: "\(outDir)/\(name)"))
}
SWIFT
	iconutil -c icns "$iconset_dir" -o "$output_icns"
}

cargo build --locked --package ropy --release --target "$bundle_target"

render_macos_icns "$logo_svg" "target/bundle/Ropy.icns"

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
