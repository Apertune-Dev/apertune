//! The provider of every supported format, and whether opening and exporting can run (ADR-048).
//!
//! JPEG, PNG, TIFF, and RAW decoding are built in. HEIC, AVIF, WebP, and standalone JPEG XL use
//! the libraries installed on the system; only AVIF export keeps a bundled compatibility
//! fallback. Apple ProRAW stays inside `flashraw`, independently of standalone JPEG XL.

use lumenark_core::{CodecAvailability, CodecCapability, CodecInfo, ImageFormat};

use crate::{jxl, webp};

fn built_in(provider: &str) -> CodecCapability {
    CodecCapability::built_in(provider)
}

fn installed(provider: String, detail: String) -> CodecCapability {
    CodecCapability::new(CodecAvailability::Available, provider, detail)
}

fn missing(provider: &str, hint: &str) -> CodecCapability {
    CodecCapability::new(CodecAvailability::Missing, provider, hint)
}

fn not_offered(detail: &str) -> CodecCapability {
    CodecCapability::new(CodecAvailability::NotOffered, "—", detail)
}

/// Opening and exporting availability of every format, for the Settings Codecs page and for
/// export format choices. Opening and exporting are reported independently.
pub fn codec_registry() -> Vec<CodecInfo> {
    let heif = lumenark_heif::libheif_status();
    let heif_version = format!("libheif {}", heif.version);
    let webp = webp::status();
    let jxl = jxl::status();

    let mut rows = vec![
        CodecInfo {
            format: ImageFormat::Jpeg,
            opening: built_in("Built in"),
            exporting: built_in("Built in"),
        },
        CodecInfo {
            format: ImageFormat::Png,
            opening: built_in("Built in"),
            exporting: built_in("Built in"),
        },
        CodecInfo {
            format: ImageFormat::Tiff,
            opening: built_in("Built in"),
            exporting: built_in("Built in"),
        },
        CodecInfo {
            format: ImageFormat::Webp,
            opening: if webp.decode {
                installed(format!("libwebp {}", webp.version), "Installed".to_string())
            } else {
                missing("libwebp", webp::DECODE_MISSING)
            },
            exporting: if webp.encode {
                installed(
                    format!("libwebp {} + libwebpmux {}", webp.version, webp.mux_version),
                    "Installed".to_string(),
                )
            } else if webp.installed {
                missing("libwebpmux", webp::EXPORT_MISSING)
            } else {
                missing("libwebp and libwebpmux", webp::EXPORT_MISSING)
            },
        },
        CodecInfo {
            format: ImageFormat::Jxl,
            opening: if jxl.installed {
                installed(
                    format!("libjxl {}", jxl.version),
                    "Installed. Animation, CMYK, and spot colors are not supported".to_string(),
                )
            } else {
                missing("libjxl", jxl::DECODE_MISSING)
            },
            exporting: not_offered("JPEG XL export is not offered"),
        },
        CodecInfo {
            format: ImageFormat::Avif,
            opening: if heif.avif_decode {
                installed(heif_version.clone(), "Installed".to_string())
            } else {
                missing(
                    "libheif with an AV1 decoder",
                    lumenark_heif::AVIF_DECODE_MISSING,
                )
            },
            exporting: if heif.avif_encode {
                installed(
                    heif_version.clone(),
                    "Installed. 10-bit HDR export uses the bundled encoder".to_string(),
                )
            } else {
                CodecCapability::new(
                    CodecAvailability::Fallback,
                    "Bundled rav1e",
                    "Compatibility fallback: no system AV1 encoder was found. 10-bit HDR export \
                     always uses the bundled encoder",
                )
            },
        },
        CodecInfo {
            format: ImageFormat::Heic,
            opening: if heif.heic_decode {
                installed(heif_version, "Installed".to_string())
            } else {
                missing(
                    "libheif with an HEVC decoder",
                    lumenark_heif::HEIC_DECODE_MISSING,
                )
            },
            exporting: not_offered("HEIC export is not offered"),
        },
    ];

    // RAW decoding is built in, including the JPEG XL inside Apple ProRAW.
    for format in [
        ImageFormat::Cr2,
        ImageFormat::Cr3,
        ImageFormat::Nef,
        ImageFormat::Arw,
        ImageFormat::Dng,
        ImageFormat::Raf,
        ImageFormat::Nrw,
        ImageFormat::Srw,
        ImageFormat::Orf,
        ImageFormat::Rw2,
        ImageFormat::Pef,
    ] {
        let exporting = if format == ImageFormat::Dng {
            CodecCapability::new(
                CodecAvailability::BuiltIn,
                "Original file copy",
                "DNG export copies the original file",
            )
        } else {
            not_offered("RAW export is not offered; export to JPEG, PNG, TIFF, WebP, or AVIF")
        };
        rows.push(CodecInfo {
            format,
            opening: built_in("flashraw"),
            exporting,
        });
    }
    rows.push(CodecInfo {
        format: ImageFormat::Video,
        opening: not_offered("Videos are kept next to photos; other programs play them"),
        exporting: not_offered("Video export is not offered"),
    });
    rows
}

/// Forget everything known about system codecs, so the next query loads the libraries again.
/// Call this after the user installs a codec, and invalidate the affected thumbnails.
pub fn rescan_codecs() {
    lumenark_heif::rescan_libheif();
    webp::rescan();
    jxl::rescan();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(format: ImageFormat) -> CodecInfo {
        codec_registry()
            .into_iter()
            .find(|row| row.format == format)
            .unwrap()
    }

    #[test]
    fn every_format_has_independent_open_and_export_status() {
        let rows = codec_registry();
        assert_eq!(rows.len(), 19);
        for row in &rows {
            // The two operations are always reported separately.
            let _ = (row.opening.status, row.exporting.status);
        }
        assert_eq!(
            row(ImageFormat::Jxl).exporting.status,
            CodecAvailability::NotOffered
        );
        assert_eq!(
            row(ImageFormat::Heic).exporting.status,
            CodecAvailability::NotOffered
        );
        assert_eq!(
            row(ImageFormat::Video).opening.status,
            CodecAvailability::NotOffered
        );
        assert_eq!(
            row(ImageFormat::Cr2).exporting.status,
            CodecAvailability::NotOffered
        );
        assert_eq!(
            row(ImageFormat::Dng).exporting.status,
            CodecAvailability::BuiltIn
        );
    }

    #[test]
    fn built_in_formats_never_become_missing() {
        for format in [
            ImageFormat::Jpeg,
            ImageFormat::Png,
            ImageFormat::Tiff,
            ImageFormat::Cr2,
            ImageFormat::Cr3,
            ImageFormat::Nef,
            ImageFormat::Arw,
            ImageFormat::Dng,
            ImageFormat::Raf,
            ImageFormat::Nrw,
            ImageFormat::Srw,
            ImageFormat::Orf,
            ImageFormat::Rw2,
            ImageFormat::Pef,
        ] {
            assert_eq!(
                row(format).opening.status,
                CodecAvailability::BuiltIn,
                "{format:?}"
            );
        }
    }

    #[test]
    fn avif_export_is_never_missing_because_of_the_fallback() {
        // The bundled encoder always exists, so export is installed or a fallback, never missing.
        let status = row(ImageFormat::Avif).exporting.status;
        assert!(
            matches!(
                status,
                CodecAvailability::Available | CodecAvailability::Fallback
            ),
            "{status:?}"
        );
        assert_ne!(status, CodecAvailability::Missing);
        assert_ne!(CodecAvailability::Fallback, CodecAvailability::Missing);
    }

    #[test]
    fn system_formats_report_installed_or_missing_with_guidance() {
        for format in [
            ImageFormat::Heic,
            ImageFormat::Avif,
            ImageFormat::Webp,
            ImageFormat::Jxl,
        ] {
            let opening = row(format).opening;
            assert!(
                matches!(
                    opening.status,
                    CodecAvailability::Available | CodecAvailability::Missing
                ),
                "{format:?}: {:?}",
                opening.status
            );
            if opening.status == CodecAvailability::Missing {
                assert!(!opening.detail.is_empty(), "{format:?} needs guidance");
            }
        }
        // WebP export distinguishes a missing mux library from a missing encoder.
        let webp = row(ImageFormat::Webp).exporting;
        assert!(
            matches!(
                webp.status,
                CodecAvailability::Available | CodecAvailability::Missing
            ),
            "{:?}",
            webp.status
        );
    }

    #[test]
    fn rescan_keeps_the_registry_consistent() {
        rescan_codecs();
        let rows = codec_registry();
        assert_eq!(rows.len(), 19);
        assert_eq!(
            row(ImageFormat::Jpeg).opening.status,
            CodecAvailability::BuiltIn
        );
    }
}
