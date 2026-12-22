"""Generate Arch Linux PKGBUILDs for Ropy (Python 3.11+)."""
import argparse
import hashlib
import json
from pathlib import Path
import re

REPO_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_ICON = REPO_ROOT / "assets" / "logo.svg"
DEFAULT_DESKTOP = REPO_ROOT / "packaging" / "aur" / "ropy-bin" / "ropy.desktop"
STABLE_VERSION_RE = re.compile(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")
SHA256_DIGEST_RE = re.compile(r"sha256:([0-9a-f]{64})")
PKGVER_LINE_RE = re.compile(r"^pkgver=(.+)$", re.MULTILINE)
PKGREL_LINE_RE = re.compile(r"^pkgrel=([1-9][0-9]*)$", re.MULTILINE)


def sha256_file(path: Path) -> str:
    """Return the lowercase hex SHA-256 digest of a file."""
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def arch_version(tag: str, prerelease: bool) -> str:
    """Keep alpha, beta and rc below the final release in pacman's ordering."""
    version = tag.removeprefix("v")
    base, _, suffix = version.partition("-")
    if STABLE_VERSION_RE.fullmatch(base):
        if version == base:
            return base
        if prerelease and re.fullmatch(r"(alpha|beta|rc)(?:\.(?:0|[1-9][0-9]*))?", suffix):
            return base + suffix
    raise ValueError(f"Unsupported release tag for this channel: {tag!r}")


def parse_pkgbuild_version(content: str) -> tuple[str, int] | None:
    """Extract (pkgver, pkgrel) from an existing PKGBUILD, or None if missing."""
    ver_match = PKGVER_LINE_RE.search(content)
    rel_match = PKGREL_LINE_RE.search(content)
    if not ver_match or not rel_match:
        return None
    return ver_match.group(1).strip().strip("'\""), int(rel_match.group(1))


def render_pkgbuild(
    tag: str,
    archive_sha256: str,
    icon_sha256: str,
    desktop_sha256: str,
    pkgrel: int = 1,
    *,
    prerelease: bool = False,
    icon_format: str = "svg",
) -> str:
    """Render a recipe without changing the upstream tag in download URLs."""
    pkgver = arch_version(tag, prerelease)
    package = "ropy-prerelease-bin" if prerelease else "ropy-bin"
    description = "prerelease channel" if prerelease else "prebuilt binary"
    source_tag = "$pkgver" if tag == pkgver else tag
    if icon_format == "svg":
        icon_target = "icons/hicolor/scalable/apps/ropy.svg"
    elif icon_format == "png":
        icon_target = "pixmaps/ropy.png"
    else:
        raise ValueError("Expected a PNG or SVG icon")
    if pkgrel < 1:
        raise ValueError(f"pkgrel must be >= 1, got: {pkgrel}")
    for label, digest in (
        ("archive_sha256", archive_sha256),
        ("icon_sha256", icon_sha256),
        ("desktop_sha256", desktop_sha256),
    ):
        if not re.fullmatch(r"[0-9a-f]{64}", digest):
            raise ValueError(f"Invalid SHA-256 hex digest for {label}: {digest!r}")

    return f"""# Maintainer: Student Wei <studentweis@gmail.com>
pkgname={package}
pkgver={pkgver}
pkgrel={pkgrel}
pkgdesc='A clipboard manager built with Rust and GPUI ({description})'
arch=('x86_64')
url='https://github.com/weihyo/ropy'
license=('MIT')
depends=('glibc' 'gcc-libs' 'libxcb' 'libxkbcommon' 'libxkbcommon-x11' 'libglvnd' 'wayland')
optdepends=('xdg-desktop-portal: desktop-approved global shortcuts (requires a compatible backend)')
provides=("ropy=$pkgver")
conflicts=('ropy')
options=('!strip' '!debug')
source=("ropy-$pkgver.{icon_format}::$url/raw/refs/tags/{source_tag}/assets/logo.{icon_format}"
        'ropy.desktop')
source_x86_64=("ropy-$pkgver-x86_64.tar.xz::$url/releases/download/{source_tag}/ropy-x86_64-unknown-linux-gnu.tar.xz")
sha256sums=('{icon_sha256}'
            '{desktop_sha256}')
sha256sums_x86_64=('{archive_sha256}')

package() {{
    local release_dir="$srcdir/ropy-$CARCH-unknown-linux-gnu"
    install -Dm755 "$release_dir/ropy" "$pkgdir/usr/bin/ropy"
    install -Dm644 "$release_dir/LICENSE" "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
    install -Dm644 "$srcdir/ropy.desktop" "$pkgdir/usr/share/applications/ropy.desktop"
    install -Dm644 "$srcdir/ropy-$pkgver.{icon_format}" "$pkgdir/usr/share/{icon_target}"
}}
"""


def extract_release_archive_digest(release: dict, prerelease: bool = False) -> tuple[str, str]:
    """Validate release metadata and return (tag, x86_64_archive_sha256)."""
    if release.get("isDraft") or (release.get("isPrerelease") and not prerelease):
        raise ValueError("Expected a published release for the selected channel")
    tag = release["tagName"]
    arch_version(tag, prerelease)
    name = "ropy-x86_64-unknown-linux-gnu.tar.xz"
    matches = [asset for asset in release.get("assets", []) if asset.get("name") == name]
    if len(matches) != 1:
        raise ValueError(f"Expected one release asset: {name}")
    digest = matches[0].get("digest") or ""
    match = SHA256_DIGEST_RE.fullmatch(digest)
    if not match:
        raise ValueError(f"Missing or invalid SHA-256 digest: {name}")
    return tag, match.group(1)


def render_package(
    tag: str,
    archive_sha256: str,
    icon_path: Path = DEFAULT_ICON,
    desktop_path: Path = DEFAULT_DESKTOP,
    existing_pkgbuild: str | None = None,
    pkgrel_override: int | None = None,
    prerelease: bool = False,
) -> str:
    pkgver = arch_version(tag, prerelease)
    icon_sha256 = sha256_file(icon_path)
    desktop_sha256 = sha256_file(desktop_path)

    def render(pkgrel: int) -> str:
        return render_pkgbuild(
            tag, archive_sha256, icon_sha256, desktop_sha256, pkgrel,
            prerelease=prerelease, icon_format=icon_path.suffix.removeprefix("."),
        )

    if pkgrel_override is not None:
        return render(pkgrel_override)
    existing = parse_pkgbuild_version(existing_pkgbuild or "")
    if not existing or existing[0] != pkgver:
        return render(1)
    candidate = render(existing[1])
    return candidate if candidate == existing_pkgbuild else render(existing[1] + 1)


def render_release(release: dict, *, prerelease: bool = False, **options) -> str:
    tag, digest = extract_release_archive_digest(release, prerelease)
    return render_package(tag, digest, prerelease=prerelease, **options)


def render_local(tag: str, archive_path: Path, *, prerelease: bool = False, **options) -> str:
    arch_version(tag, prerelease)
    return render_package(tag, sha256_file(archive_path), prerelease=prerelease, **options)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prerelease", action="store_true", help="Build ropy-prerelease-bin")
    parser.add_argument("--release-json", type=Path)
    parser.add_argument("--icon", type=Path, default=DEFAULT_ICON)
    parser.add_argument("--desktop", type=Path, default=DEFAULT_DESKTOP)
    parser.add_argument("--existing-pkgbuild", type=Path)
    parser.add_argument("--pkgrel", type=int)
    parser.add_argument("tag", nargs="?", help="Exact Git release tag, including any v prefix")
    parser.add_argument("archive", nargs="?", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()

    existing = (
        args.existing_pkgbuild.read_text(encoding="utf-8")
        if args.existing_pkgbuild and args.existing_pkgbuild.is_file()
        else None
    )

    if args.release_json and (args.tag is not None or args.archive is not None):
        parser.error("Do not pass positional tag or archive with --release-json")

    options = dict(
        icon_path=args.icon, desktop_path=args.desktop, existing_pkgbuild=existing,
        pkgrel_override=args.pkgrel, prerelease=args.prerelease,
    )
    if args.release_json:
        content = render_release(
            json.loads(args.release_json.read_text(encoding="utf-8")), **options
        )
    elif args.tag and args.archive:
        content = render_local(args.tag, args.archive, **options)
    else:
        parser.error("Provide --release-json or both tag and archive")

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(content, encoding="utf-8")


if __name__ == "__main__":
    main()
