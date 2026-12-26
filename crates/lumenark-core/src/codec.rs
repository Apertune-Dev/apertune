//! Image codec capabilities and provider failures.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::ImageFormat;

/// An operation that needs a codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CodecOperation {
    Open,
    Export,
}

impl fmt::Display for CodecOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Open => "open",
            Self::Export => "export",
        })
    }
}

/// Whether an operation can use a codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodecAvailability {
    BuiltIn,
    Available,
    Fallback,
    NotOffered,
    Missing,
}

impl CodecAvailability {
    pub fn name(self) -> &'static str {
        match self {
            Self::BuiltIn => "Built in",
            Self::Available => "Installed",
            Self::Fallback => "Compatibility fallback",
            Self::NotOffered => "Not offered",
            Self::Missing => "Missing",
        }
    }

    pub fn is_usable(self) -> bool {
        matches!(self, Self::BuiltIn | Self::Available | Self::Fallback)
    }
}

/// The provider of one operation for one format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecCapability {
    pub status: CodecAvailability,
    pub provider: String,
    /// Version, limitation, or recovery guidance for the user.
    pub detail: String,
}

impl CodecCapability {
    pub fn new(
        status: CodecAvailability,
        provider: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            status,
            provider: provider.into(),
            detail: detail.into(),
        }
    }

    pub fn built_in(provider: impl Into<String>) -> Self {
        Self::new(CodecAvailability::BuiltIn, provider, "Always available")
    }

    pub fn not_offered() -> Self {
        Self::new(
            CodecAvailability::NotOffered,
            "—",
            "This operation is not offered",
        )
    }

    pub fn is_usable(&self) -> bool {
        self.status.is_usable()
    }
}

/// Opening and exporting providers of one image format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecInfo {
    pub format: ImageFormat,
    pub opening: CodecCapability,
    pub exporting: CodecCapability,
}

/// A required codec provider is not installed or cannot handle the operation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Cannot {operation} {format} with {provider}: {hint}")]
pub struct MissingCodec {
    pub format: ImageFormat,
    pub operation: CodecOperation,
    pub provider: String,
    pub hint: String,
}

impl MissingCodec {
    pub fn new(
        format: ImageFormat,
        operation: CodecOperation,
        provider: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            format,
            operation,
            provider: provider.into(),
            hint: hint.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn availability_distinguishes_fallback_from_missing() {
        assert!(CodecAvailability::BuiltIn.is_usable());
        assert!(CodecAvailability::Available.is_usable());
        assert!(CodecAvailability::Fallback.is_usable());
        assert!(!CodecAvailability::NotOffered.is_usable());
        assert!(!CodecAvailability::Missing.is_usable());
        assert_eq!(CodecAvailability::Fallback.name(), "Compatibility fallback");
    }

    #[test]
    fn missing_codec_keeps_operation_and_guidance() {
        let error = MissingCodec::new(
            ImageFormat::Avif,
            CodecOperation::Open,
            "libheif with AV1",
            "Install the AV1 decoder and restart",
        );
        let message = error.to_string();
        assert!(message.contains("open avif"), "{message}");
        assert!(message.contains("libheif with AV1"), "{message}");
        assert!(message.contains("Install the AV1 decoder"), "{message}");
    }
}
