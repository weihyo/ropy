# macOS installation

Prebuilt macOS releases target Apple Silicon (`arm64`); Intel Macs can [build from source](development.md). Use the [Homebrew commands](../README.md#macos) for the stable or prerelease channel, or download the Apple Silicon DMG (`ropy-aarch64-apple-darwin.dmg`) from [Releases](https://github.com/weihyo/ropy/releases). Current releases are unsigned and not notarized.

## Homebrew channels

Both Casks install `Ropy.app`, so choose only one. To switch channels, quit Ropy and uninstall the channel currently installed with `brew uninstall --cask ropy` or `brew uninstall --cask ropy@prerelease`, then install the other channel. Uninstalling keeps your clipboard history and settings.

The self-hosted Homebrew Cask removes the quarantine attribute from the installed Ropy bundle automatically. Updates are managed through Homebrew.

## Manual DMG installation

1. Verify the download source and checksum before installing an unsigned build.
2. Open the DMG and drag `Ropy.app` to Applications.
3. If macOS blocks the app, allow it in **System Settings → Privacy & Security**.

Alternatively, for the verified app installed in the default Applications folder, run the following command (prefix with `sudo` only if you receive a permission error):

```sh
xattr -r -d com.apple.quarantine /Applications/Ropy.app
```

Launch Ropy and open its history from the tray icon or global shortcut. For settings and confirmation modes, see [Configuration](configuration.md).
