//! Download, verify and stage an update without changing the running installation.

use std::{
    io::{self, Read},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

use super::{
    errors::UpdateError,
    models::{ReleaseInfo, UpdateStatus},
};

const HEX_CHARS: &[u8; 16] = b"0123456789abcdef";
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
const MAX_DOWNLOAD_STDERR_BYTES: u64 = 8 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 10_000;
const MAX_EXTRACTED_BYTES: u64 = 1024 * 1024 * 1024;
#[cfg(not(target_os = "windows"))]
const MAX_XZ_MEMORY_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DownloadProgress {
    Complete,
    Incomplete,
}

/// Download and verify a release, then stage its executable or application bundle.
/// Progress and phase changes are sent to the foreground update controller.
pub(crate) fn download_and_stage(
    release: &ReleaseInfo,
    progress_tx: &async_channel::Sender<UpdateStatus>,
) -> Result<(), UpdateError> {
    let installation = super::installation::Installation::current()?;
    let target = installation.target()?;
    let checksum_url = required_checksum_url(release)?;
    super::http::validate_https_url(&release.download_url)?;
    super::http::validate_https_url(checksum_url)?;
    let tmp_dir = tempfile::tempdir().map_err(UpdateError::Io)?;
    let asset_path = tmp_dir.path().join(if cfg!(target_os = "windows") {
        "update.zip"
    } else {
        "update.tar.xz"
    });

    // 1. Download the archive
    tracing::info!(url = %release.download_url, dest = %asset_path.display(), size = release.asset_size, "downloading update asset");
    download_file(
        &release.download_url,
        &asset_path,
        release.asset_size,
        progress_tx,
    )?;

    // 2. Verify checksum before extracting executable content.
    tracing::info!("verifying checksum");
    let _ = progress_tx.send_blocking(UpdateStatus::Verifying);
    verify_checksum(&asset_path, checksum_url)?;

    let _ = progress_tx.send_blocking(UpdateStatus::Extracting);
    let extracted = tmp_dir.path().join("extracted");
    std::fs::create_dir(&extracted)?;
    let binary_path = extract_binary(&asset_path, &extracted)?;
    let payload = if installation.is_bundle() {
        let app = extracted.join("Ropy.app");
        if !app.join("Contents/Info.plist").is_file() || !app.join("Contents/MacOS/ropy").is_file()
        {
            return Err(UpdateError::Extract(
                "archive does not contain a complete Ropy.app".into(),
            ));
        }
        app
    } else {
        binary_path
    };
    let _ = progress_tx.send_blocking(UpdateStatus::Staging);
    super::transaction::Transaction::stage(
        target,
        &payload,
        installation.is_bundle(),
        &release.version,
    )?;
    tracing::info!("update staged; restart required");
    Ok(())
}

fn required_checksum_url(release: &ReleaseInfo) -> Result<&str, UpdateError> {
    if release.checksum_url.trim().is_empty() {
        return Err(UpdateError::MissingChecksumAsset(format!(
            "release {}",
            release.version
        )));
    }
    Ok(&release.checksum_url)
}

/// Download `url` into `dest`, reporting progress via `progress_tx`.
///
/// Uses `curl` subprocess with piped stdout to stream the download and track
/// progress, avoiding macOS firewall restrictions on raw sockets.
fn download_file(
    url: &str,
    dest: &Path,
    total_size: u64,
    progress_tx: &async_channel::Sender<UpdateStatus>,
) -> Result<(), UpdateError> {
    use std::process::Stdio;

    let mut curl_command = super::http::CurlCommandBuilder::new(url)
        .with_download_timeouts()
        .into_command();

    let mut file = std::fs::File::create(dest)?;
    let mut child = curl_command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| UpdateError::Network(format!("failed to launch curl: {error}")))?;
    let (Some(mut stdout_pipe), Some(stderr_pipe)) = (child.stdout.take(), child.stderr.take())
    else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(UpdateError::Network("failed to capture curl stdio".into()));
    };

    let (stream_result, stderr_bytes) = std::thread::scope(|scope| {
        let stderr_task = scope.spawn(move || read_bounded_stderr(stderr_pipe));
        let stream_result =
            stream_download_bytes(&mut stdout_pipe, &mut file, total_size, progress_tx);
        drop(stdout_pipe);
        if stream_result.is_err() {
            let _ = child.kill();
        }
        let stderr_bytes = stderr_task.join().unwrap_or_default();
        (stream_result, stderr_bytes)
    });

    let status = child.wait()?;
    let outcome = stream_result?;
    finalize_download(
        outcome,
        status.success(),
        &status.to_string(),
        &stderr_bytes,
    )?;
    file.sync_all()?;
    Ok(())
}

fn read_bounded_stderr(mut reader: impl Read) -> Vec<u8> {
    let mut buffer = Vec::new();
    let _ = reader
        .by_ref()
        .take(MAX_DOWNLOAD_STDERR_BYTES)
        .read_to_end(&mut buffer);
    let _ = io::copy(&mut reader, &mut io::sink());
    buffer
}

fn finalize_download(
    outcome: DownloadProgress,
    success: bool,
    status: &str,
    stderr: &[u8],
) -> Result<(), UpdateError> {
    if !success {
        let stderr = String::from_utf8_lossy(stderr);
        let stderr = stderr.trim();
        let detail = if stderr.is_empty() {
            format!("curl download failed (exit {status})")
        } else {
            format!("curl download failed (exit {status}): {stderr}")
        };
        return Err(UpdateError::Network(detail));
    }
    if outcome == DownloadProgress::Incomplete {
        return Err(UpdateError::Network("incomplete update download".into()));
    }
    Ok(())
}

fn stream_download_bytes(
    reader: &mut impl Read,
    file: &mut impl io::Write,
    total_size: u64,
    progress_tx: &async_channel::Sender<UpdateStatus>,
) -> Result<DownloadProgress, UpdateError> {
    let mut downloaded = 0_u64;
    let mut last_progress = std::time::Instant::now();
    let mut buf = [0_u8; 8192];
    loop {
        let count = reader.read(&mut buf)?;
        if count == 0 {
            break;
        }
        downloaded += count as u64;
        if downloaded > total_size || downloaded > MAX_DOWNLOAD_BYTES {
            return Err(UpdateError::Network(
                "download exceeded expected size".into(),
            ));
        }
        file.write_all(&buf[..count])?;
        if total_size > 0 && last_progress.elapsed() >= std::time::Duration::from_millis(100) {
            #[expect(
                clippy::cast_precision_loss,
                reason = "progress only needs sub-percent accuracy"
            )]
            let progress = downloaded as f32 / total_size as f32;
            let _ = progress_tx.try_send(UpdateStatus::Downloading(progress.min(1.0)));
            last_progress = std::time::Instant::now();
        }
    }
    if downloaded != total_size {
        return Ok(DownloadProgress::Incomplete);
    }
    let _ = progress_tx.send_blocking(UpdateStatus::Downloading(1.0));
    Ok(DownloadProgress::Complete)
}

/// Download the `.sha256` file and verify the asset against it.
fn verify_checksum(asset_path: &Path, checksum_url: &str) -> Result<(), UpdateError> {
    let checksum_body = super::http::CurlCommandBuilder::new(checksum_url)
        .with_api_timeouts()
        .execute_to_string()?;

    // Checksum sidecars use "<hex>  <filename>\n" or "<hex> *<filename>\n"
    let expected_hex = parse_checksum(&checksum_body)?;

    let actual_hex = compute_sha256_hex(asset_path)?;

    if actual_hex != expected_hex {
        return Err(UpdateError::ChecksumMismatch {
            expected: expected_hex,
            actual: actual_hex,
        });
    }
    Ok(())
}

fn parse_checksum(checksum_body: &str) -> Result<String, UpdateError> {
    let checksum = checksum_body.split_whitespace().next().unwrap_or("");
    if checksum.len() != 64 || !checksum.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(UpdateError::InvalidChecksum(
            "expected exactly 64 hexadecimal characters".to_string(),
        ));
    }
    Ok(checksum.to_ascii_lowercase())
}

pub(super) fn compute_sha256_hex(asset_path: &Path) -> Result<String, UpdateError> {
    let mut hasher = Sha256::new();
    let mut file = std::fs::File::open(asset_path)?;
    let mut buffer = [0_u8; 8 * 1024];

    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }

    let digest = hasher.finalize();
    let mut hex_output = String::with_capacity(digest.len() * 2);

    for byte in digest {
        hex_output.push(char::from(HEX_CHARS[usize::from(byte >> 4)]));
        hex_output.push(char::from(HEX_CHARS[usize::from(byte & 0x0f)]));
    }

    Ok(hex_output)
}

/// Extract the `ropy` (or `ropy.exe`) binary from the archive and return its
/// path inside `out_dir`.
fn extract_binary(archive_path: &Path, out_dir: &Path) -> Result<PathBuf, UpdateError> {
    let name = archive_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();

    if name.ends_with(".tar.xz") {
        extract_tar_xz(archive_path, out_dir)
    } else if name.ends_with(".zip") {
        extract_zip(archive_path, out_dir)
    } else {
        Err(UpdateError::Extract(format!(
            "unsupported archive format: {name}"
        )))
    }
}

#[cfg(not(target_os = "windows"))]
struct BoundedReader<R> {
    inner: R,
    read: u64,
    limit: u64,
}

#[cfg(not(target_os = "windows"))]
impl<R> BoundedReader<R> {
    const fn new(inner: R, limit: u64) -> Self {
        Self {
            inner,
            read: 0,
            limit,
        }
    }
}

#[cfg(not(target_os = "windows"))]
impl<R: Read> Read for BoundedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let remaining = self.limit.saturating_sub(self.read);
        let max_len = usize::try_from(remaining.saturating_add(1))
            .unwrap_or(usize::MAX)
            .min(buf.len());
        let count = self.inner.read(&mut buf[..max_len])?;
        self.read = self.read.saturating_add(count as u64);
        if self.read > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "archive stream exceeded size limit",
            ));
        }
        Ok(count)
    }
}

/// Extract a `.tar.xz` archive (macOS / Linux)
#[cfg(not(target_os = "windows"))]
fn extract_tar_xz(archive_path: &Path, out_dir: &Path) -> Result<PathBuf, UpdateError> {
    extract_tar_xz_with_limits(
        archive_path,
        out_dir,
        MAX_ARCHIVE_ENTRIES,
        MAX_EXTRACTED_BYTES,
    )
}

#[cfg(not(target_os = "windows"))]
fn extract_tar_xz_with_limits(
    archive_path: &Path,
    out_dir: &Path,
    max_entries: usize,
    max_bytes: u64,
) -> Result<PathBuf, UpdateError> {
    let file = std::fs::File::open(archive_path)?;
    let stream = xz2::stream::Stream::new_stream_decoder(MAX_XZ_MEMORY_BYTES, 0)
        .map_err(|error| UpdateError::Extract(error.to_string()))?;
    let decompressor = xz2::read::XzDecoder::new_stream(file, stream);
    let bounded = BoundedReader::new(decompressor, max_bytes);
    let mut archive = tar::Archive::new(bounded);

    let mut total = 0_u64;
    for (count, entry) in archive
        .entries()
        .map_err(|error| UpdateError::Extract(error.to_string()))?
        .enumerate()
    {
        let mut entry = entry.map_err(|error| UpdateError::Extract(error.to_string()))?;
        total = total.saturating_add(entry.size());
        let kind = entry.header().entry_type();
        if count >= max_entries || total > max_bytes || !(kind.is_file() || kind.is_dir()) {
            return Err(UpdateError::Extract(
                "unsupported or oversized archive entry".into(),
            ));
        }
        if !entry
            .unpack_in(out_dir)
            .map_err(|error| UpdateError::Extract(error.to_string()))?
        {
            return Err(UpdateError::Extract(
                "archive entry escapes destination".into(),
            ));
        }
    }

    find_binary_in_dir(out_dir)
}

/// Stub for Windows – `.tar.xz` is not expected on this platform.
#[cfg(target_os = "windows")]
fn extract_tar_xz(_archive_path: &Path, _out_dir: &Path) -> Result<PathBuf, UpdateError> {
    Err(UpdateError::Extract(
        "tar.xz extraction is not supported on Windows".into(),
    ))
}

/// Extract a `.zip` archive (Windows)
#[cfg(target_os = "windows")]
fn extract_zip(archive_path: &Path, out_dir: &Path) -> Result<PathBuf, UpdateError> {
    let file = std::fs::File::open(archive_path)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| UpdateError::Extract(e.to_string()))?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(UpdateError::Extract(
            "unsupported or oversized archive entry".into(),
        ));
    }
    let mut total = 0_u64;
    for ix in 0..archive.len() {
        let entry = archive
            .by_index(ix)
            .map_err(|error| UpdateError::Extract(error.to_string()))?;
        total = total.saturating_add(entry.size());
        if total > MAX_EXTRACTED_BYTES
            || entry.enclosed_name().is_none()
            || entry.is_symlink()
            || (!entry.is_file() && !entry.is_dir())
        {
            return Err(UpdateError::Extract(
                "unsupported or oversized archive entry".into(),
            ));
        }
    }
    let options = zip::read::ExtractOptions::default()
        .symlink_action(zip::read::SymlinkExtractAction::NoExtract)
        .enforce_header_consistency(true);
    archive
        .extract_with_options(out_dir, options)
        .map_err(|e| UpdateError::Extract(e.to_string()))?;

    find_binary_in_dir(out_dir)
}

/// Stub for non-Windows – `.zip` is not expected on this platform.
#[cfg(not(target_os = "windows"))]
fn extract_zip(_archive_path: &Path, _out_dir: &Path) -> Result<PathBuf, UpdateError> {
    Err(UpdateError::Extract(
        "zip extraction is not supported on this platform".into(),
    ))
}

/// Walk `dir` and find the first file named `ropy` or `ropy.exe`.
fn find_binary_in_dir(dir: &Path) -> Result<PathBuf, UpdateError> {
    for entry in walkdir(dir)? {
        let name = entry.file_name().unwrap_or_default().to_string_lossy();
        if name == "ropy" || name == "ropy.exe" {
            return Ok(entry);
        }
    }
    Err(UpdateError::Extract(
        "could not find ropy binary in extracted archive".into(),
    ))
}

/// Simple recursive directory walk (avoids adding the `walkdir` crate).
fn walkdir(dir: &Path) -> Result<Vec<PathBuf>, UpdateError> {
    let mut result = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            result.extend(walkdir(&path)?);
        } else {
            result.push(path);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;

    #[test]
    fn test_stream_download_short_payload_marks_incomplete() -> Result<(), UpdateError> {
        let (tx, _rx) = async_channel::bounded(8);
        let mut output = Vec::new();
        let outcome = stream_download_bytes(&mut &b"abc"[..], &mut output, 4, &tx)?;
        assert_eq!(outcome, DownloadProgress::Incomplete);
        assert_matches!(
            finalize_download(outcome, true, "exit status: 0", b""),
            Err(UpdateError::Network(message)) if message.contains("incomplete update download")
        );
        Ok(())
    }

    #[test]
    fn test_stream_download_oversized_payload_aborts_immediately() {
        let (tx, _rx) = async_channel::bounded(8);
        let mut output = Vec::new();
        assert_matches!(
            stream_download_bytes(&mut &b"abcde"[..], &mut output, 4, &tx),
            Err(UpdateError::Network(message)) if message.contains("exceeded expected size")
        );
    }

    #[test]
    fn test_finalize_download_curl_failure_preserves_exit_status_and_stderr() {
        let result = finalize_download(
            DownloadProgress::Incomplete,
            false,
            "exit status: 22",
            b"curl: (22) The requested URL returned error: 404\n",
        );

        assert_matches!(
            result,
            Err(UpdateError::Network(message))
                if message.contains("exit status: 22")
                    && message.contains("returned error: 404")
                    && !message.contains("incomplete update download")
        );
    }

    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "A complete in-memory download must report its final progress"
    )]
    fn test_stream_download_valid_payload_reports_completion() {
        let (tx, rx) = async_channel::bounded(8);
        let mut output = Vec::new();
        let outcome = stream_download_bytes(&mut &b"archive"[..], &mut output, 7, &tx).unwrap();
        assert_eq!(outcome, DownloadProgress::Complete);
        assert_eq!(output, b"archive");
        assert_eq!(rx.try_recv().unwrap(), UpdateStatus::Downloading(1.0));
    }

    #[test]
    #[expect(clippy::expect_used, reason = "The sample checksum is a valid digest")]
    fn test_parse_checksum_when_valid_returns_normalized_hash() {
        let checksum =
            "A948904F2F0F479B8F8197694B30184B0D2ED1C1CD2A1EC0FB85D299A192A447  ropy.tar.xz\n";

        let parsed = parse_checksum(checksum).expect("checksum should parse");

        assert_eq!(
            parsed,
            "a948904f2f0f479b8f8197694b30184b0d2ed1c1cd2a1ec0fb85d299a192a447"
        );
    }

    #[rstest::rstest]
    #[case("")]
    #[case("abcdef")]
    #[case("z948904f2f0f479b8f8197694b30184b0d2ed1c1cd2a1ec0fb85d299a192a447")]
    fn test_parse_checksum_when_malformed_returns_error(#[case] checksum: &str) {
        assert_matches!(
            parse_checksum(checksum),
            Err(UpdateError::InvalidChecksum(_))
        );
    }

    #[test]
    fn test_required_checksum_url_when_missing_returns_error_before_download() {
        let release = ReleaseInfo {
            version: "0.6.0".to_string(),
            release_notes: String::new(),
            download_url: "https://example.com/ropy.tar.xz".to_string(),
            checksum_url: String::new(),
            asset_size: 1,
        };

        assert_matches!(
            required_checksum_url(&release),
            Err(UpdateError::MissingChecksumAsset(_))
        );
    }

    #[cfg(not(target_os = "windows"))]
    fn write_tar_xz(
        archive_path: &Path,
        build: impl FnOnce(&mut tar::Builder<xz2::write::XzEncoder<std::fs::File>>) -> io::Result<()>,
    ) -> io::Result<()> {
        let file = std::fs::File::create(archive_path)?;
        let encoder = xz2::write::XzEncoder::new(file, 1);
        let mut builder = tar::Builder::new(encoder);
        build(&mut builder)?;
        let encoder = builder.into_inner()?;
        encoder.finish()?;
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn test_extract_tar_xz_valid_archive_preserves_binary() -> Result<(), Box<dyn std::error::Error>>
    {
        let tmp = tempfile::tempdir()?;
        let archive_path = tmp.path().join("update.tar.xz");
        write_tar_xz(&archive_path, |builder| {
            let payload = b"ropy unix fixture";
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o755);
            header.set_size(payload.len() as u64);
            builder.append_data(&mut header, "ropy-unix/ropy", &payload[..])
        })?;
        let out_dir = tmp.path().join("extracted");
        std::fs::create_dir(&out_dir)?;

        let binary = extract_binary(&archive_path, &out_dir)?;

        assert_eq!(binary, out_dir.join("ropy-unix/ropy"));
        assert_eq!(std::fs::read(binary)?, b"ropy unix fixture");
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn test_extract_tar_xz_parent_path_rejects_escape() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let archive_path = tmp.path().join("update.tar.xz");
        write_tar_xz(&archive_path, |builder| {
            let payload = b"outside destination";
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_mode(0o755);
            header.set_size(payload.len() as u64);
            let name = b"../escape";
            let Some(gnu) = header.as_gnu_mut() else {
                return Err(io::Error::other("expected GNU tar header"));
            };
            gnu.name[..name.len()].copy_from_slice(name);
            header.set_cksum();
            builder.append(&header, &payload[..])
        })?;
        let out_dir = tmp.path().join("extracted");
        std::fs::create_dir(&out_dir)?;

        assert_matches!(
            extract_binary(&archive_path, &out_dir),
            Err(UpdateError::Extract(_))
        );
        assert!(!tmp.path().join("escape").exists());
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    #[rstest::rstest]
    #[case(tar::EntryType::Symlink)]
    #[case(tar::EntryType::Link)]
    fn test_extract_tar_xz_link_entry_rejects_archive(
        #[case] entry_type: tar::EntryType,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let archive_path = tmp.path().join("update.tar.xz");
        write_tar_xz(&archive_path, |builder| {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(entry_type);
            header.set_mode(0o755);
            header.set_size(0);
            builder.append_link(&mut header, "ropy", "/etc/passwd")
        })?;
        let out_dir = tmp.path().join("extracted");
        std::fs::create_dir(&out_dir)?;

        assert_matches!(
            extract_binary(&archive_path, &out_dir),
            Err(UpdateError::Extract(_))
        );
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn test_extract_tar_xz_oversized_archive_rejects_extraction()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::io::Write as _;

        let tmp = tempfile::tempdir()?;
        let declared_huge = tmp.path().join("huge-header.tar.xz");
        {
            let file = std::fs::File::create(&declared_huge)?;
            let mut encoder = xz2::write::XzEncoder::new(file, 1);
            let mut header = tar::Header::new_gnu();
            header.set_path("ropy")?;
            header.set_entry_type(tar::EntryType::Regular);
            header.set_mode(0o755);
            header.set_size(MAX_EXTRACTED_BYTES + 1);
            header.set_cksum();
            encoder.write_all(header.as_bytes())?;
            encoder.write_all(&[0_u8; 1024])?;
            encoder.finish()?;
        }
        let out_dir = tmp.path().join("extracted-huge");
        std::fs::create_dir(&out_dir)?;
        assert_matches!(
            extract_binary(&declared_huge, &out_dir),
            Err(UpdateError::Extract(_))
        );

        let stream_over_limit = tmp.path().join("stream-limit.tar.xz");
        write_tar_xz(&stream_over_limit, |builder| {
            let payload = vec![b'x'; 2048];
            let mut header = tar::Header::new_gnu();
            header.set_mode(0o755);
            header.set_size(payload.len() as u64);
            builder.append_data(&mut header, "ropy", payload.as_slice())
        })?;
        let limited_dir = tmp.path().join("extracted-limited");
        std::fs::create_dir(&limited_dir)?;
        assert_matches!(
            extract_tar_xz_with_limits(&stream_over_limit, &limited_dir, MAX_ARCHIVE_ENTRIES, 1024),
            Err(UpdateError::Extract(_))
        );
        Ok(())
    }

    #[cfg(target_os = "windows")]
    #[rstest::rstest]
    #[case(zip::CompressionMethod::Stored)]
    #[case(zip::CompressionMethod::Deflated)]
    fn test_extract_zip_supported_compression_preserves_binary(
        #[case] compression: zip::CompressionMethod,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use std::io::Write as _;

        let tmp = tempfile::tempdir()?;
        let archive_path = tmp.path().join("update.zip");
        let file = std::fs::File::create(&archive_path)?;
        let mut archive = zip::ZipWriter::new(file);
        archive.start_file(
            "ropy-windows/ropy.exe",
            zip::write::SimpleFileOptions::default().compression_method(compression),
        )?;
        archive.write_all(b"ropy update fixture")?;
        archive.finish()?;
        let out_dir = tmp.path().join("extracted");
        std::fs::create_dir(&out_dir)?;

        let binary = extract_binary(&archive_path, &out_dir)?;

        assert_eq!(binary, out_dir.join("ropy-windows/ropy.exe"));
        assert_eq!(std::fs::read(binary)?, b"ropy update fixture");
        Ok(())
    }

    #[cfg(target_os = "windows")]
    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "The malicious archive must be created successfully before extraction is tested"
    )]
    fn test_extract_zip_parent_path_rejects_before_writing() {
        use std::io::Write as _;

        let tmp = tempfile::tempdir().unwrap();
        let archive_path = tmp.path().join("update.zip");
        let file = std::fs::File::create(&archive_path).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        archive
            .start_file("../escape.exe", zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(b"outside destination").unwrap();
        archive.finish().unwrap();
        let out_dir = tmp.path().join("extracted");
        std::fs::create_dir(&out_dir).unwrap();

        assert_matches!(
            extract_binary(&archive_path, &out_dir),
            Err(UpdateError::Extract(_))
        );
        assert!(!tmp.path().join("escape.exe").exists());
        assert_eq!(std::fs::read_dir(out_dir).unwrap().count(), 0);
    }

    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "The fixture contains the requested binary at the root"
    )]
    fn test_find_binary_in_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let bin_path = tmp.path().join("ropy");
        std::fs::write(&bin_path, b"fake").unwrap();

        let found = find_binary_in_dir(tmp.path()).unwrap();
        assert_eq!(found, bin_path);
    }

    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "The fixture contains the requested binary in a nested directory"
    )]
    fn test_find_binary_in_nested_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let nested = tmp.path().join("ropy-aarch64-apple-darwin");
        std::fs::create_dir_all(&nested).unwrap();
        let bin_path = nested.join("ropy");
        std::fs::write(&bin_path, b"fake").unwrap();

        let found = find_binary_in_dir(tmp.path()).unwrap();
        assert_eq!(found, bin_path);
    }

    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "The empty search fixture must contain only the unrelated file"
    )]
    fn test_find_binary_missing() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("readme.txt"), b"hi").unwrap();

        let result = find_binary_in_dir(tmp.path());
        assert!(result.is_err());
    }

    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "The checksum fixture must be readable before comparing the digest"
    )]
    fn test_compute_sha256_hex_reads_file_content_expected() {
        let tmp = tempfile::tempdir().unwrap();
        let asset_path = tmp.path().join("asset.bin");
        std::fs::write(&asset_path, b"ropy checksum fixture").unwrap();

        let actual = compute_sha256_hex(&asset_path).unwrap();

        assert_eq!(
            actual,
            "e480cb6fb62b8a6be76827b9e23059e7e82730289a575088f2ce14956806b865"
        );
    }
}
