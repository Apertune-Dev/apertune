//! Safe wrappers around a dynamically loaded libjxl (ADR-048).
//!
//! Only pixel decoding happens here. Headers, orientation, and metadata boxes are parsed with
//! `jxl-oxide` in the parent module, which is never a fallback pixel decoder.
#![allow(unsafe_code)]

use std::ffi::{c_int, c_void};
use std::fmt;
use std::ptr::null;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use libloading::Library;

#[cfg(target_os = "linux")]
const JXL_NAMES: &[&str] = &[
    "libjxl.so.0.11",
    "libjxl.so.0.10",
    "libjxl.so.0.9",
    "libjxl.so.0.8",
    "libjxl.so.0.7",
    "libjxl.so.0.6",
    "libjxl.so.0",
    "libjxl.so",
];
#[cfg(target_os = "macos")]
const JXL_NAMES: &[&str] = &[
    "libjxl.0.11.dylib",
    "libjxl.0.dylib",
    "libjxl.dylib",
    "/opt/homebrew/lib/libjxl.dylib",
    "/usr/local/lib/libjxl.dylib",
];
#[cfg(target_os = "windows")]
const JXL_NAMES: &[&str] = &["libjxl.dll", "jxl.dll"];
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
const JXL_NAMES: &[&str] = &[];

#[cfg(target_os = "linux")]
pub(crate) const DECODE_MISSING: &str = "JPEG XL photos need libjxl. On Fedora, install libjxl; \
    on Ubuntu and Debian, libjxl0.7 or libjxl0.11. Then restart the app";
#[cfg(not(target_os = "linux"))]
pub(crate) const DECODE_MISSING: &str = "JPEG XL photos need libjxl. Install the JPEG XL library \\
    for your operating system, for example with Homebrew on macOS. Then restart the app";

// JxlDecoderStatus values from jxl/decode.h.
const SUCCESS: c_int = 0;
const ERROR: c_int = 1;
const NEED_MORE_INPUT: c_int = 2;
const NEED_IMAGE_OUT_BUFFER: c_int = 5;
const BASIC_INFO: c_int = 0x40;
const COLOR_ENCODING: c_int = 0x100;
const FULL_IMAGE: c_int = 0x1000;

// JxlDataType and JxlEndianness values from jxl/types.h.
const TYPE_UINT8: u32 = 2;
const NATIVE_ENDIAN: u32 = 0;
// JxlColorProfileTarget from jxl/decode.h: the profile that describes the decoded pixels.
const TARGET_DATA: c_int = 1;

#[derive(Debug)]
pub(crate) enum FfiError {
    Missing(&'static str),
    Failure(String),
}

impl fmt::Display for FfiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(message) => f.write_str(message),
            Self::Failure(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for FfiError {}

type Result<T> = std::result::Result<T, FfiError>;

fn failure(message: impl Into<String>) -> FfiError {
    FfiError::Failure(message.into())
}

#[repr(C)]
struct JxlDecoder {
    _private: [u8; 0],
}

/// JxlPixelFormat from jxl/types.h. C enums are 32-bit ints.
#[repr(C)]
struct PixelFormat {
    num_channels: u32,
    data_type: u32,
    endianness: u32,
    align: usize,
}

macro_rules! functions {
    ($name:ident { $($function:ident($($argument:ty),*) $(-> $result:ty)?;)* }) => {
        #[allow(non_snake_case)]
        struct $name {
            $($function: unsafe extern "C" fn($($argument),*) $(-> $result)?,)*
        }

        impl $name {
            /// # Safety
            ///
            /// The library must implement these exact C signatures and stay loaded while the
            /// functions are used.
            unsafe fn new(library: &Library) -> std::result::Result<Self, libloading::Error> {
                Ok(Self {
                    $($function: unsafe {
                        *library.get(concat!(stringify!($function), "\0").as_bytes())?
                    },)*
                })
            }
        }
    };
}

functions! {
    JxlApi {
        JxlDecoderVersion() -> u32;
        JxlDecoderCreate(*const c_void) -> *mut JxlDecoder;
        JxlDecoderDestroy(*mut JxlDecoder);
        JxlDecoderSubscribeEvents(*mut JxlDecoder, c_int) -> c_int;
        JxlDecoderSetKeepOrientation(*mut JxlDecoder, c_int) -> c_int;
        JxlDecoderSetInput(*mut JxlDecoder, *const u8, usize) -> c_int;
        JxlDecoderCloseInput(*mut JxlDecoder);
        JxlDecoderProcessInput(*mut JxlDecoder) -> c_int;
        JxlDecoderImageOutBufferSize(*const JxlDecoder, *const PixelFormat, *mut usize) -> c_int;
        JxlDecoderSetImageOutBuffer(*mut JxlDecoder, *const PixelFormat, *mut u8, usize) -> c_int;
        JxlDecoderGetICCProfileSize(*const JxlDecoder, c_int, *mut usize) -> c_int;
        JxlDecoderGetColorAsICCProfile(*const JxlDecoder, c_int, *mut u8, usize) -> c_int;
    }
}

struct LoadedJxl {
    api: JxlApi,
    version: String,
    _library: Library,
}

/// JxlDecoderVersion packs the version as major * 1_000_000 + minor * 1000 + patch.
fn version(number: u32) -> String {
    format!(
        "{}.{}.{}",
        number / 1_000_000,
        (number / 1000) % 1000,
        number % 1000
    )
}

fn load(names: &[&str]) -> Option<LoadedJxl> {
    for &name in names {
        // SAFETY: Loading only runs the library's own initialization.
        let library = match unsafe { Library::new(name) } {
            Ok(library) => library,
            Err(error) => {
                tracing::info!(library = name, %error, "libjxl is not available");
                continue;
            }
        };
        // SAFETY: These are the stable public libjxl C signatures. The library is stored with
        // the API for as long as any function pointer is used.
        let api = match unsafe { JxlApi::new(&library) } {
            Ok(api) => api,
            Err(error) => {
                tracing::warn!(library = name, %error, "libjxl has an incompatible interface");
                continue;
            }
        };
        // SAFETY: The version function takes no arguments and has no other requirements.
        let version = unsafe { version((api.JxlDecoderVersion)()) };
        return Some(LoadedJxl {
            api,
            version,
            _library: library,
        });
    }
    None
}

type Cache = Option<Arc<LoadedJxl>>;

fn cache() -> &'static RwLock<Option<Cache>> {
    static LOADED: OnceLock<RwLock<Option<Cache>>> = OnceLock::new();
    LOADED.get_or_init(|| RwLock::new(None))
}

fn loaded() -> Option<Arc<LoadedJxl>> {
    let cache = cache();
    let cached = cache.read().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some(loaded) = cached {
        return loaded;
    }
    let loaded = load(JXL_NAMES).map(Arc::new);
    *cache.write().unwrap_or_else(PoisonError::into_inner) = Some(loaded.clone());
    loaded
}

pub(crate) fn rescan() {
    *cache().write().unwrap_or_else(PoisonError::into_inner) = None;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JxlStatus {
    pub installed: bool,
    pub version: String,
}

pub(crate) fn status() -> JxlStatus {
    let loaded = loaded();
    JxlStatus {
        installed: loaded.is_some(),
        version: loaded.map_or_else(
            || "Not installed".to_string(),
            |loaded| loaded.version.clone(),
        ),
    }
}

pub(crate) fn check_decode() -> Result<()> {
    loaded()
        .map(|_| ())
        .ok_or(FfiError::Missing(DECODE_MISSING))
}

/// A decoder that is destroyed exactly once, while its library stays loaded.
struct Decoder(*mut JxlDecoder, Arc<LoadedJxl>);

impl Decoder {
    fn new(loaded: Arc<LoadedJxl>) -> Result<Self> {
        // SAFETY: A null memory manager selects the default allocator.
        let pointer = unsafe { (loaded.api.JxlDecoderCreate)(null()) };
        if pointer.is_null() {
            return Err(failure("libjxl could not create a decoder"));
        }
        Ok(Self(pointer, loaded))
    }

    fn call(&self, status: c_int) -> Result<c_int> {
        if status == ERROR {
            return Err(failure("libjxl rejected the image or the request"));
        }
        Ok(status)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: The decoder was created by this library and is destroyed exactly once. The
        // `Arc` keeps the library loaded for the call.
        unsafe { (self.1.api.JxlDecoderDestroy)(self.0) };
    }
}

/// Pixels in the requested channel count, with the ICC profile of the actual output.
pub(crate) struct Decoded {
    pub pixels: Vec<u8>,
    pub icc: Vec<u8>,
}

/// Decode the first still image to 8-bit samples with `num_channels` channels per pixel.
///
/// Orientation is retained, so the caller applies it exactly once. The color profile is read
/// with the data-target color API; if it cannot be determined, the file fails rather than being
/// interpreted with the wrong colors.
pub(crate) fn decode(file: &[u8], num_channels: u32) -> Result<Decoded> {
    let loaded = loaded().ok_or(FfiError::Missing(DECODE_MISSING))?;
    let decoder = Decoder::new(loaded)?;
    let api = &decoder.1.api;
    let format = PixelFormat {
        num_channels,
        data_type: TYPE_UINT8,
        endianness: NATIVE_ENDIAN,
        align: 0,
    };
    // SAFETY: Every call uses the live decoder, valid pointers, and the formats above. The input
    // stays alive and unchanged until decoding finishes; output buffers are owned here.
    unsafe {
        let events = BASIC_INFO | COLOR_ENCODING | FULL_IMAGE;
        decoder.call((api.JxlDecoderSubscribeEvents)(decoder.0, events))?;
        // JXL_TRUE: keep the stored orientation for the caller to apply.
        decoder.call((api.JxlDecoderSetKeepOrientation)(decoder.0, 1))?;
        decoder.call((api.JxlDecoderSetInput)(
            decoder.0,
            file.as_ptr(),
            file.len(),
        ))?;
        (api.JxlDecoderCloseInput)(decoder.0);

        let mut icc = None;
        let mut pixels = None;
        loop {
            match (api.JxlDecoderProcessInput)(decoder.0) {
                SUCCESS => break,
                ERROR => return Err(failure("libjxl could not decode the image")),
                NEED_MORE_INPUT => {
                    return Err(failure("the JPEG XL file is incomplete"));
                }
                BASIC_INFO => {
                    // Dimensions come from `jxl-oxide`; no large JxlBasicInfo struct is needed.
                }
                COLOR_ENCODING => {
                    let mut size = 0_usize;
                    let status =
                        (api.JxlDecoderGetICCProfileSize)(decoder.0, TARGET_DATA, &mut size);
                    if status == SUCCESS && size > 0 {
                        let mut profile = vec![0_u8; size];
                        let status = (api.JxlDecoderGetColorAsICCProfile)(
                            decoder.0,
                            TARGET_DATA,
                            profile.as_mut_ptr(),
                            size,
                        );
                        if status == SUCCESS {
                            icc = Some(profile);
                        }
                    }
                }
                NEED_IMAGE_OUT_BUFFER => {
                    let mut size = 0_usize;
                    decoder.call((api.JxlDecoderImageOutBufferSize)(
                        decoder.0, &format, &mut size,
                    ))?;
                    let mut buffer = vec![0_u8; size];
                    decoder.call((api.JxlDecoderSetImageOutBuffer)(
                        decoder.0,
                        &format,
                        buffer.as_mut_ptr(),
                        size,
                    ))?;
                    pixels = Some(buffer);
                }
                FULL_IMAGE => {
                    // The whole frame is ready; SUCCESS follows on the next call.
                }
                other => {
                    return Err(failure(format!("unexpected libjxl status {other}")));
                }
            }
        }
        let icc = icc.ok_or_else(|| {
            failure("the color profile of the JPEG XL output could not be determined")
        })?;
        let pixels = pixels.ok_or_else(|| failure("libjxl returned no image buffer"))?;
        Ok(Decoded { pixels, icc })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_library_name_is_missing() {
        assert!(load(&["libjxl-definitely-not-installed.so"]).is_none());
    }

    #[test]
    fn host_version_is_reported_when_installed() {
        let status = status();
        if status.installed {
            assert!(status.version.contains('.'), "{}", status.version);
        }
    }

    #[test]
    fn a_library_with_the_wrong_interface_is_rejected() {
        // libwebp has none of the libjxl symbols, so it cannot serve as the decoder.
        for name in [
            "libwebp.so.7",
            "libwebp.so",
            "libwebp.7.dylib",
            "libwebp.dylib",
            "libwebp.dll",
        ] {
            // SAFETY: Loading only runs the library's own initialization.
            if unsafe { Library::new(name) }.is_ok() {
                assert!(load(&[name]).is_none(), "{name} is not libjxl");
                return;
            }
        }
        // No libwebp on this host; nothing to test.
    }

    #[test]
    fn rescan_forgets_the_loaded_library() {
        let _ = loaded();
        rescan();
        assert!(
            cache()
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none()
        );
    }
}
