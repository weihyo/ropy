# X11 clipboard benchmark

Run `bash scripts/bench/clipboard/run.sh` on Linux with Rust, Xvfb, `xauth` and GNU `timeout`. To select libraries, append names such as `clipkit arboard`. Do not run the binary on a personal display: it replaces the clipboard. The script removes inherited display variables, starts a private Xvfb server for each case and disables X server resets between clients. This workspace pins [clipkit 0.1.1](https://crates.io/crates/clipkit/0.1.1) from crates.io with `image` enabled. Its separate lockfile keeps `arboard` and `clipboard-rs` out of Ropy's dependency graph.

## What the numbers measure

- Each library uses a writer and a reader in separate processes. Writes measure the public call up to its return, including format preparation, not the time until another application pastes. Libraries differ in how much work they defer. Reads include transfer and conversion to UTF-8 or RGBA. The reader verifies the entire result, including an alternating first byte, outside the timed section.
- Start with a short Unicode string, 10 MiB of ASCII or an encoded 3840 × 2160 PNG. This is the cached-image workload, not a raw-pixel encoding test. The writer passes an owned input prepared before timing. For libraries that require pixels, it decodes the input during the write. The fixture is synthetic, not a photograph. Writer memory is Linux `VmHWM` for the whole process including fixture generation; it excludes the reader and X server.
- Discard one warm-up, then report the median of 31 short-text or 7 large-payload samples. For a comparison, repeat three times on the same machine with idle CPUs and separate build directories. Cargo archives normalize file timestamps: do not extract a new version over a previously compiled source tree.
- For watchers, count distinct values read from 12 copies spaced 100 ms apart after startup. Use the same clipkit writer for both watchers in a given build. The three-second idle measurements report process CPU ticks and voluntary context switches across worker threads, not hardware wakeups. Zero ticks does not prove zero CPU usage. The harness has no arboard watcher adapter.

## Local reference measurements

Linux ARM64 VM, six virtual CPUs, 8 GiB RAM, Rust 1.100.0, Cargo release profile, Xvfb 21.1.22. Each cell is the median of three runs. Both clipkit builds were measured locally before publication. The source for “clipkit after” matches the published 0.1.0 release. The baseline is the first local clipkit 0.1.0 package before connection reuse, alias sharing and PNG passthrough (SHA-256 `9837d8a9dc9758329426b7fa02d5919abcc738708432d3b604cc15640bb0d7d3`). Its only harness adjustment was to decode the cached PNG and call `image` instead of `validated_png`.

| Library | Workload | Write (ms) | Read (ms) | Peak writer RSS (MiB) |
| --- | --- | ---: | ---: | ---: |
| clipkit before | Short text | 0.653 | 0.821 | 7.3 |
| clipkit before | 10 MiB text | 25.456 | 6.321 | 121.6 |
| clipkit before | 4K PNG | 96.036 | 74.139 | 116.2 |
| clipkit after | Short text | 0.118 | 0.389 | 5.4 |
| clipkit after | 10 MiB text | 0.984 | 5.323 | 46.8 |
| clipkit after | 4K PNG | 69.111 | 72.809 | 72.9 |
| arboard 3.7.0 | Short text | 0.007 | 1.390 | 5.2 |
| arboard 3.7.0 | 10 MiB text | 0.209 | 7.937 | 36.2 |
| arboard 3.7.0 | 4K PNG | 92.342 | 74.907 | 128.6 |
| clipboard-rs 0.3.5 | Short text | 0.159 | 53.650 | 5.3 |
| clipboard-rs 0.3.5 | 10 MiB text | 0.725 | 61.675 | 56.7 |
| clipboard-rs 0.3.5 | 4K PNG | 97.812 | 126.784 | 145.7 |

Both clipkit builds read 12/12 values; clipboard-rs read 3/12. Both reported zero idle CPU ticks (100 ticks per second); worker threads recorded 0 and 6 voluntary context switches respectively. These results describe this X11 workload, not other desktop backends or a guaranteed capture rate. In particular, arboard returned earlier on text writes.
