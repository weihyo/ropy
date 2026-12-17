//! Shared `curl` command builder.
//!
//! Keeps update HTTP flags consistent across release checks and downloads.

#[cfg(windows)]
use std::os::windows::process::CommandExt as _;
use std::{
    io::{self, Read as _},
    process::{Command, Stdio},
};

#[cfg(windows)]
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use super::errors::UpdateError;

pub(crate) const CONNECT_TIMEOUT_SECS: u32 = 15;
pub(crate) const API_REQUEST_MAX_TIME_SECS: u32 = 30;
pub(crate) const DOWNLOAD_REQUEST_MAX_TIME_SECS: u32 = 600;
const HTTP_STATUS_MARKER: &str = "__ROPY_HTTP_STATUS__:";
const HTTP_STATUS_WRITE_OUT: &str = "__ROPY_HTTP_STATUS__:%{http_code}";
const MAX_RESPONSE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_STDERR_BYTES: u64 = 64 * 1024;

pub(crate) fn validate_https_url(url: &str) -> Result<(), UpdateError> {
    let rest = url
        .strip_prefix("https://")
        .filter(|rest| !rest.is_empty())
        .ok_or_else(|| UpdateError::Parse("update URL must use https://".into()))?;
    if rest
        .bytes()
        .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
    {
        return Err(UpdateError::Parse(
            "update URL contains invalid characters".into(),
        ));
    }
    Ok(())
}

pub(crate) struct CurlCommandBuilder {
    command: Command,
}

#[derive(Debug)]
struct CurlOutput {
    success: bool,
    status: String,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    stdout_truncated: bool,
}

impl CurlCommandBuilder {
    pub(crate) fn new(url: &str) -> Self {
        let mut command = Command::new("curl");
        command.args([
            "-sSL",
            "--globoff",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "-H",
            &format!("User-Agent: ropy/{}", env!("CARGO_PKG_VERSION")),
            "--url",
            url,
        ]);
        #[cfg(windows)]
        command.creation_flags(CREATE_NO_WINDOW);
        Self { command }
    }

    pub(crate) fn header(mut self, value: &str) -> Self {
        self.command.args(["-H", value]);
        self
    }

    pub(crate) fn connect_timeout(mut self, seconds: u32) -> Self {
        self.command
            .args(["--connect-timeout", &seconds.to_string()]);
        self
    }

    pub(crate) fn max_time(mut self, seconds: u32) -> Self {
        self.command.args(["--max-time", &seconds.to_string()]);
        self
    }

    /// Standard policy for short-lived metadata requests (update manifests and checksums).
    pub(crate) fn with_api_timeouts(self) -> Self {
        self.connect_timeout(CONNECT_TIMEOUT_SECS)
            .max_time(API_REQUEST_MAX_TIME_SECS)
    }

    /// Standard policy for large asset downloads — much longer max-time
    /// because release archives can run into hundreds of MB.
    pub(crate) fn with_download_timeouts(self) -> Self {
        self.connect_timeout(CONNECT_TIMEOUT_SECS)
            .max_time(DOWNLOAD_REQUEST_MAX_TIME_SECS)
    }

    /// Run to completion, capture the final HTTP status, and decode stdout as
    /// UTF-8. HTTP failures retain their response body so callers can
    /// distinguish service rate limits from connection failures.
    pub(crate) fn execute_to_string(self) -> Result<String, UpdateError> {
        self.execute_with(run_bounded_command)
    }

    fn execute_with(
        mut self,
        runner: impl FnOnce(&mut Command) -> io::Result<CurlOutput>,
    ) -> Result<String, UpdateError> {
        self.command.args(["--write-out", HTTP_STATUS_WRITE_OUT]);
        let output = runner(&mut self.command).map_err(|e| {
            tracing::error!(error = %e, "failed to launch curl");
            UpdateError::Network(format!("failed to launch curl: {e}"))
        })?;

        if output.stdout_truncated
            || u64::try_from(output.stdout.len()).unwrap_or(u64::MAX) > MAX_RESPONSE_BYTES
        {
            tracing::error!("curl response exceeded size limit");
            return Err(UpdateError::Network("response exceeded size limit".into()));
        }

        if !output.success {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let (body, http_status) = split_lossy_response(&stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            tracing::error!(
                status = %output.status,
                http_status = ?http_status,
                stderr = %stderr,
                body = %body,
                "curl request failed"
            );
            return Err(curl_failure(&output.status, http_status, body, &stderr));
        }

        match String::from_utf8(output.stdout) {
            Ok(stdout) => {
                let (body, http_status) = parse_http_response(&stdout)?;
                if !(200..300).contains(&http_status) {
                    tracing::error!(status = http_status, body = %body, "HTTP request failed");
                    return Err(curl_failure(
                        &format!("HTTP {http_status}"),
                        Some(http_status),
                        body,
                        "",
                    ));
                }
                Ok(body.to_string())
            }
            Err(error) => {
                let lossy = String::from_utf8_lossy(error.as_bytes());
                if let Ok((body, http_status)) = parse_http_response(&lossy)
                    && !(200..300).contains(&http_status)
                {
                    tracing::error!(status = http_status, body = %body, "HTTP request failed");
                    return Err(curl_failure(
                        &format!("HTTP {http_status}"),
                        Some(http_status),
                        body,
                        "",
                    ));
                }
                tracing::error!(error = %error, "response body is not valid UTF-8");
                Err(UpdateError::Network(format!(
                    "invalid UTF-8 in response: {error}"
                )))
            }
        }
    }

    /// Escape hatch for callers that need piped stdio (streaming downloads
    /// with progress tracking) and therefore can't go through
    /// [`Self::execute_to_string`].
    pub(crate) fn into_command(mut self) -> Command {
        self.command.arg("--fail");
        self.command
    }
}

fn run_bounded_command(command: &mut Command) -> io::Result<CurlOutput> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (Some(stdout_pipe), Some(stderr_pipe)) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::other("failed to capture curl stdio"));
    };

    let (stdout_result, stderr_result) = std::thread::scope(|scope| {
        let stderr_task =
            scope.spawn(move || read_bounded_and_drain(stderr_pipe, MAX_STDERR_BYTES));
        let stdout_result = read_bounded(stdout_pipe, MAX_RESPONSE_BYTES);
        if !matches!(stdout_result, Ok((_, false))) {
            let _ = child.kill();
        }
        let stderr_result = stderr_task
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("stderr reader thread panicked")));
        (stdout_result, stderr_result)
    });
    let status = child.wait()?;
    let (stdout, stdout_truncated) = stdout_result?;
    let stderr = stderr_result.unwrap_or_default();

    Ok(CurlOutput {
        success: status.success(),
        status: status.to_string(),
        stdout,
        stderr,
        stdout_truncated,
    })
}

fn read_bounded(reader: impl io::Read, limit: u64) -> io::Result<(Vec<u8>, bool)> {
    let mut buffer = Vec::new();
    let max_read = limit.saturating_add(1);
    reader.take(max_read).read_to_end(&mut buffer)?;
    let exceeded = u64::try_from(buffer.len()).unwrap_or(u64::MAX) > limit;
    if exceeded {
        let cap = usize::try_from(limit).unwrap_or(usize::MAX);
        buffer.truncate(cap);
    }
    Ok((buffer, exceeded))
}

fn read_bounded_and_drain(mut reader: impl io::Read, limit: u64) -> io::Result<Vec<u8>> {
    let mut buffer = Vec::new();
    reader.by_ref().take(limit).read_to_end(&mut buffer)?;
    let _ = io::copy(&mut reader, &mut io::sink());
    Ok(buffer)
}

fn split_lossy_response(stdout: &str) -> (&str, Option<u16>) {
    stdout
        .rsplit_once(HTTP_STATUS_MARKER)
        .map_or((stdout, None), |(body, status)| {
            (body, status.trim().parse().ok())
        })
}

fn parse_http_response(response: &str) -> Result<(&str, u16), UpdateError> {
    let (body, status) = response.rsplit_once(HTTP_STATUS_MARKER).ok_or_else(|| {
        UpdateError::Network("curl response did not include an HTTP status".into())
    })?;
    let status = status
        .parse()
        .map_err(|e| UpdateError::Network(format!("invalid HTTP status '{status}': {e}")))?;
    Ok((body, status))
}

fn curl_failure(status: &str, http_status: Option<u16>, body: &str, stderr: &str) -> UpdateError {
    if http_status == Some(429) || body.to_ascii_lowercase().contains("rate limit exceeded") {
        return UpdateError::RateLimited;
    }

    let body = body.trim();
    let stderr = stderr.trim();
    let detail = if stderr.is_empty() {
        body.chars().take(512).collect()
    } else if body.is_empty() {
        stderr.to_string()
    } else {
        let snippet: String = body.chars().take(512).collect();
        format!("{stderr}; {snippet}")
    };

    UpdateError::Network(format!("HTTP request failed ({status}): {detail}"))
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;

    fn request_mock(http_status: u16, body: &str) -> Result<String, UpdateError> {
        let output = CurlOutput {
            success: true,
            status: "exit status: 0".to_string(),
            stdout: format!("{body}{HTTP_STATUS_MARKER}{http_status}").into_bytes(),
            stderr: Vec::new(),
            stdout_truncated: false,
        };

        CurlCommandBuilder::new("https://mock.invalid/release").execute_with(|command| {
            let args = command_args(command);
            assert!(
                args.windows(2)
                    .any(|pair| pair == ["--write-out", HTTP_STATUS_WRITE_OUT])
            );
            Ok(output)
        })
    }

    fn command_args(command: &Command) -> Vec<String> {
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[rstest::rstest]
    #[case("https://example.com/archive.tar.xz")]
    #[case("https://weihyo.github.io/ropy/updates/latest.json")]
    fn test_validate_https_url_accepts_valid_https_urls(#[case] url: &str) {
        assert!(validate_https_url(url).is_ok());
    }

    #[rstest::rstest]
    #[case("")]
    #[case("https://")]
    #[case("http://example.com/archive.tar.xz")]
    #[case("-o/tmp/pwn")]
    #[case("https://example.com/archive name.tar.xz")]
    #[case("https://example.com/archive\n.tar.xz")]
    #[case("https://example.com/archive\0.tar.xz")]
    fn test_validate_https_url_rejects_invalid_urls(#[case] url: &str) {
        assert_matches!(validate_https_url(url), Err(UpdateError::Parse(_)));
    }

    #[test]
    fn test_curl_command_builder_passes_globoff_and_url_option() {
        let command =
            CurlCommandBuilder::new("https://example.com/release-[1].tar.xz").into_command();

        let args = command_args(&command);
        assert!(args.iter().any(|arg| arg == "--globoff"));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--url", "https://example.com/release-[1].tar.xz"])
        );
    }

    #[test]
    fn test_with_api_timeouts_appends_expected_args() {
        let command = CurlCommandBuilder::new("https://example.com")
            .with_api_timeouts()
            .into_command();

        let args = command_args(&command);
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--connect-timeout", "15"])
        );
        assert!(args.windows(2).any(|pair| pair == ["--max-time", "30"]));
    }

    #[test]
    fn test_with_download_timeouts_appends_expected_args() {
        let command = CurlCommandBuilder::new("https://example.com/archive.tar.xz")
            .with_download_timeouts()
            .into_command();

        let args = command_args(&command);
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--connect-timeout", "15"])
        );
        assert!(args.windows(2).any(|pair| pair == ["--max-time", "600"]));
    }

    #[test]
    fn test_curl_failure_with_github_rate_limit_body_returns_rate_limited_error() {
        let error = curl_failure(
            "exit status: 22",
            Some(403),
            r#"{"message":"API rate limit exceeded for 192.0.2.1."}"#,
            "curl: (22) The requested URL returned error: 403",
        );

        assert_matches!(error, UpdateError::RateLimited);
    }

    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "The fixture contains a valid HTTP status trailer"
    )]
    fn test_parse_http_response_separates_body_and_status() {
        let (body, status) =
            parse_http_response(r#"{"tag_name":"0.6.0"}__ROPY_HTTP_STATUS__:200"#).unwrap();

        assert_eq!(body, r#"{"tag_name":"0.6.0"}"#);
        assert_eq!(status, 200);
    }

    #[test]
    #[expect(
        clippy::unwrap_used,
        reason = "The mock returns a successful response with a known body"
    )]
    fn test_execute_to_string_when_mock_returns_success_returns_response_body() {
        let expected = r#"{"tag_name":"0.6.0","body":"Mock release","assets":[]}"#;

        let actual = request_mock(200, expected).unwrap();

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_execute_to_string_when_mock_returns_rate_limit_returns_rate_limited_error() {
        let body = r#"{"message":"API rate limit exceeded for 192.0.2.1."}"#;

        let result = request_mock(403, body);

        assert_matches!(result, Err(UpdateError::RateLimited));
    }

    #[test]
    fn test_execute_to_string_when_mock_returns_http_429_returns_rate_limited_error() {
        let result = request_mock(429, "Too Many Requests");

        assert_matches!(result, Err(UpdateError::RateLimited));
    }

    #[test]
    fn test_execute_to_string_when_curl_fails_with_non_utf8_body_preserves_status_and_stderr() {
        let result = CurlCommandBuilder::new("https://mock.invalid/release").execute_with(|_| {
            Ok(CurlOutput {
                success: false,
                status: "exit status: 56".to_string(),
                stdout: vec![0xff, 0xfe, 0x80],
                stderr: b"curl: (56) Recv failure".to_vec(),
                stdout_truncated: false,
            })
        });

        assert_matches!(
            result,
            Err(UpdateError::Network(message))
                if message.contains("exit status: 56")
                    && message.contains("curl: (56) Recv failure")
                    && !message.contains("UTF-8")
        );
    }

    #[test]
    fn test_execute_to_string_when_response_exceeds_size_limit_returns_network_error() {
        let result = CurlCommandBuilder::new("https://mock.invalid/release").execute_with(|_| {
            Ok(CurlOutput {
                success: false,
                status: "signal: 9".to_string(),
                stdout: Vec::new(),
                stderr: Vec::new(),
                stdout_truncated: true,
            })
        });

        assert_matches!(
            result,
            Err(UpdateError::Network(message)) if message.contains("response exceeded size limit")
        );
    }

    #[test]
    fn test_read_bounded_flags_streams_exceeding_limit() -> io::Result<()> {
        let (exact, exact_exceeded) = read_bounded(&b"abcde"[..], 5)?;
        assert_eq!(exact, b"abcde");
        assert!(!exact_exceeded);

        let (capped, exceeded) = read_bounded(&b"abcdef"[..], 5)?;
        assert_eq!(capped, b"abcde");
        assert!(exceeded);
        Ok(())
    }
}
