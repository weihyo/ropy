use std::sync::{Arc, Mutex};

use async_channel::Sender as CompletionSender;
use sha2::{Digest as _, Sha256};
use thiserror::Error;

/// Pin the first successful probe for both workers. A failed connection at
/// startup must not permanently disable later copies.
#[derive(Clone, Default)]
pub(crate) struct ClipboardBackend(Arc<Mutex<Option<clipkit::Backend>>>);

impl ClipboardBackend {
    fn get(&self) -> Result<clipkit::Backend, clipkit::ClipboardError> {
        let mut selected = crate::utils::lock_or_recover(&self.0);
        if let Some(backend) = &*selected {
            return Ok(backend.clone());
        }
        let backend = clipkit::Backend::detect()?;
        *selected = Some(backend.clone());
        drop(selected);
        tracing::info!(?backend, "selected clipboard backend");
        Ok(backend)
    }
}

/// Capture acknowledgements and retryable deduplication.
pub mod capture;
pub(crate) use capture::{
    ClipboardCapture, CopyTracker, clear_tracked_history, clear_tracked_ordinary_history,
    delete_tracked_record,
};

/// Clipboard event monitoring and ingestion.
pub mod listener;
/// Clipboard write-back pipeline.
pub mod writer;

#[derive(Debug)]
pub(crate) enum ClipboardEvent {
    Text(String),
    Image(crate::repository::assets::PendingImage),
    Files(String),
    RichText {
        plain_text: String,
        html: Option<String>,
        rtf: Option<String>,
    },
}

pub(crate) type ClipboardWriteResult = Result<(), ClipboardWriteError>;

#[derive(Debug, Error)]
pub(crate) enum ClipboardWriteError {
    #[error("clipboard operation failed: {0}")]
    Clipboard(String),
    #[error("failed to load clipboard image: {0}")]
    Image(#[from] std::io::Error),
    #[error("cannot copy an empty file list")]
    EmptyFileList,
}

pub(crate) enum CopyRequest {
    Text {
        text: String,
        completion: CompletionSender<ClipboardWriteResult>,
    },
    Image {
        path: String,
        completion: CompletionSender<ClipboardWriteResult>,
    },
    Files {
        paths: Vec<String>,
        completion: CompletionSender<ClipboardWriteResult>,
    },
    RichText {
        plain_text: String,
        html: Option<String>,
        rtf: Option<String>,
        completion: CompletionSender<ClipboardWriteResult>,
    },
}

impl CopyRequest {
    const fn completion(&self) -> &CompletionSender<ClipboardWriteResult> {
        match self {
            Self::Text { completion, .. }
            | Self::Image { completion, .. }
            | Self::Files { completion, .. }
            | Self::RichText { completion, .. } => completion,
        }
    }

    pub(crate) const fn text_with_completion(
        text: String,
        completion: CompletionSender<ClipboardWriteResult>,
    ) -> Self {
        Self::Text { text, completion }
    }

    pub(crate) const fn image_with_completion(
        path: String,
        completion: CompletionSender<ClipboardWriteResult>,
    ) -> Self {
        Self::Image { path, completion }
    }

    pub(crate) const fn files_with_completion(
        paths: Vec<String>,
        completion: CompletionSender<ClipboardWriteResult>,
    ) -> Self {
        Self::Files { paths, completion }
    }

    pub(crate) const fn rich_text_with_completion(
        plain_text: String,
        html: Option<String>,
        rtf: Option<String>,
        completion: CompletionSender<ClipboardWriteResult>,
    ) -> Self {
        Self::RichText {
            plain_text,
            html,
            rtf,
            completion,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LastCopyState {
    Text { len: usize, digest: [u8; 32] },
    RichText(u64),
    Image(u64),
    Files(u64),
}

impl LastCopyState {
    pub(crate) fn text(text: &str) -> Self {
        Self::Text {
            len: text.len(),
            digest: Sha256::digest(text.as_bytes()).into(),
        }
    }
}
