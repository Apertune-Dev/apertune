//! Safe wrappers around dynamically loaded libwebp and libwebpmux.
#![allow(unsafe_code)]

use std::ffi::{c_char, c_int, c_void};
use std::fmt;
use std::ptr::{null, null_mut};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use image::RgbaImage;
use libloading::Library;

#[cfg(target_os = "linux")]
const WEBP_NAMES: &[&str] = &["libwebp.so.7", "libwebp.so.6", "libwebp.so"];
#[cfg(target_os = "macos")]
const WEBP_NAMES: &[&str] = &[
    "libwebp.7.dylib",
    "libwebp.dylib",
    "/opt/homebrew/lib/libwebp.dylib",
    "/usr/local/lib/libwebp.dylib",
];
#[cfg(target_os = "windows")]
const WEBP_NAMES: &[&str] = &["libwebp.dll"];
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
const WEBP_NAMES: &[&str] = &[];

#[cfg(target_os = "linux")]
const MUX_NAMES: &[&str] = &["libwebpmux.so.3", "libwebpmux.so.2", "libwebpmux.so"];
#[cfg(target_os = "macos")]
const MUX_NAMES: &[&str] = &[
    "libwebpmux.3.dylib",
    "libwebpmux.dylib",
    "/opt/homebrew/lib/libwebpmux.dylib",
    "/usr/local/lib/libwebpmux.dylib",
];
#[cfg(target_os = "windows")]
const MUX_NAMES: &[&str] = &["libwebpmux.dll"];
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
const MUX_NAMES: &[&str] = &[];

#[cfg(target_os = "linux")]
pub(crate) const DECODE_MISSING: &str = "WebP photos need libwebp. On Fedora, install libwebp; \
    on Ubuntu and Debian, libwebp7. Then restart the app";
#[cfg(not(target_os = "linux"))]
pub(crate) const DECODE_MISSING: &str = "WebP photos need libwebp. Install the WebP library for \\
    your operating system, for example with Homebrew on macOS. Then restart the app";
#[cfg(target_os = "linux")]
pub(crate) const EXPORT_MISSING: &str = "WebP export needs libwebp and libwebpmux. On Fedora, \\
    install libwebp; on Ubuntu and Debian, libwebp7 and libwebpmux3. Then restart the app";
#[cfg(not(target_os = "linux"))]
pub(crate) const EXPORT_MISSING: &str = "WebP export needs libwebp and libwebpmux. Install both \\
    WebP libraries for your operating system, for example with Homebrew on macOS. Then restart \\
    the app";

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
struct WebPData {
    bytes: *const u8,
    size: usize,
}

impl WebPData {
    fn empty() -> Self {
        Self {
            bytes: null(),
            size: 0,
        }
    }
}

#[repr(C)]
struct Mux {
    _private: [u8; 0],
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
    WebpApi {
        WebPGetDecoderVersion() -> c_int;
        WebPDecodeRGBA(*const u8, usize, *mut c_int, *mut c_int) -> *mut u8;
        WebPEncodeLosslessRGBA(*const u8, c_int, c_int, c_int, *mut *mut u8) -> usize;
        WebPFree(*mut c_void);
    }
}

functions! {
    MuxApi {
        WebPGetMuxVersion() -> c_int;
        WebPMuxCreateInternal(*const WebPData, c_int, c_int) -> *mut Mux;
        WebPMuxDelete(*mut Mux);
        WebPMuxSetChunk(*mut Mux, *const c_char, *const WebPData, c_int) -> c_int;
        WebPMuxAssemble(*mut Mux, *mut WebPData) -> c_int;
    }
}

struct LoadedWebp {
    api: WebpApi,
    version: String,
    _library: Library,
}

struct LoadedMux {
    api: MuxApi,
    version: String,
    _library: Library,
}

fn version(number: c_int) -> String {
    let number = u32::try_from(number).unwrap_or(0);
    format!(
        "{}.{}.{}",
        (number >> 16) & 0xff,
        (number >> 8) & 0xff,
        number & 0xff
    )
}

fn load_webp(names: &[&str]) -> Option<LoadedWebp> {
    for &name in names {
        // SAFETY: Loading only runs the library's own initialization.
        let library = match unsafe { Library::new(name) } {
            Ok(library) => library,
            Err(error) => {
                tracing::info!(library = name, %error, "libwebp is not available");
                continue;
            }
        };
        // SAFETY: These are the stable public libwebp C signatures. The library is stored with
        // the API for as long as any function pointer is used.
        let api = match unsafe { WebpApi::new(&library) } {
            Ok(api) => api,
            Err(error) => {
                tracing::warn!(library = name, %error, "libwebp has an incompatible interface");
                continue;
            }
        };
        // SAFETY: The version functions take no arguments and have no other requirements.
        let version = unsafe { version((api.WebPGetDecoderVersion)()) };
        return Some(LoadedWebp {
            api,
            version,
            _library: library,
        });
    }
    None
}

fn load_mux(names: &[&str]) -> Option<LoadedMux> {
    for &name in names {
        // SAFETY: Loading only runs the library's own initialization.
        let library = match unsafe { Library::new(name) } {
            Ok(library) => library,
            Err(error) => {
                tracing::info!(library = name, %error, "libwebpmux is not available");
                continue;
            }
        };
        // SAFETY: These are the stable public libwebpmux C signatures. The library is stored with
        // the API for as long as any function pointer is used.
        let api = match unsafe { MuxApi::new(&library) } {
            Ok(api) => api,
            Err(error) => {
                tracing::warn!(library = name, %error, "libwebpmux has an incompatible interface");
                continue;
            }
        };
        // SAFETY: The version function takes no arguments and has no other requirements.
        let version = unsafe { version((api.WebPGetMuxVersion)()) };
        return Some(LoadedMux {
            api,
            version,
            _library: library,
        });
    }
    None
}

type WebpCache = Option<Arc<LoadedWebp>>;
type MuxCache = Option<Arc<LoadedMux>>;

fn webp_cache() -> &'static RwLock<Option<WebpCache>> {
    static LOADED: OnceLock<RwLock<Option<WebpCache>>> = OnceLock::new();
    LOADED.get_or_init(|| RwLock::new(None))
}

fn mux_cache() -> &'static RwLock<Option<MuxCache>> {
    static LOADED: OnceLock<RwLock<Option<MuxCache>>> = OnceLock::new();
    LOADED.get_or_init(|| RwLock::new(None))
}

fn loaded_webp() -> Option<Arc<LoadedWebp>> {
    let cache = webp_cache();
    let cached = cache.read().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some(loaded) = cached {
        return loaded;
    }
    let loaded = load_webp(WEBP_NAMES).map(Arc::new);
    *cache.write().unwrap_or_else(PoisonError::into_inner) = Some(loaded.clone());
    loaded
}

fn loaded_mux() -> Option<Arc<LoadedMux>> {
    let cache = mux_cache();
    let cached = cache.read().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some(loaded) = cached {
        return loaded;
    }
    let loaded = load_mux(MUX_NAMES).map(Arc::new);
    *cache.write().unwrap_or_else(PoisonError::into_inner) = Some(loaded.clone());
    loaded
}

pub(crate) fn rescan() {
    *webp_cache().write().unwrap_or_else(PoisonError::into_inner) = None;
    *mux_cache().write().unwrap_or_else(PoisonError::into_inner) = None;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WebpStatus {
    pub installed: bool,
    pub mux_installed: bool,
    pub decode: bool,
    pub encode: bool,
    pub version: String,
    pub mux_version: String,
}

pub(crate) fn status() -> WebpStatus {
    let webp = loaded_webp();
    let mux = loaded_mux();
    status_of(webp.as_deref(), mux.as_deref())
}

fn status_of(webp: Option<&LoadedWebp>, mux: Option<&LoadedMux>) -> WebpStatus {
    WebpStatus {
        installed: webp.is_some(),
        mux_installed: mux.is_some(),
        decode: webp.is_some(),
        encode: webp.is_some() && mux.is_some(),
        version: webp.map_or_else(
            || "Not installed".to_string(),
            |loaded| loaded.version.clone(),
        ),
        mux_version: mux.map_or_else(
            || "Not installed".to_string(),
            |loaded| loaded.version.clone(),
        ),
    }
}

pub(crate) fn check_decode() -> Result<()> {
    loaded_webp()
        .map(|_| ())
        .ok_or(FfiError::Missing(DECODE_MISSING))
}

pub(crate) fn check_encode() -> Result<()> {
    if loaded_webp().is_none() || loaded_mux().is_none() {
        return Err(FfiError::Missing(EXPORT_MISSING));
    }
    Ok(())
}

struct Buffer {
    pointer: *mut u8,
    library: Arc<LoadedWebp>,
}

impl Buffer {
    fn to_vec(&self, size: usize) -> Result<Vec<u8>> {
        if self.pointer.is_null() && size > 0 {
            return Err(failure("libwebp returned no image data"));
        }
        if size == 0 {
            return Ok(Vec::new());
        }
        // SAFETY: The pointer comes from libwebp and refers to at least `size` bytes. The library
        // stays loaded through `self.library`, and the buffer is not mutated while it is copied.
        Ok(unsafe { std::slice::from_raw_parts(self.pointer, size) }.to_vec())
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        if !self.pointer.is_null() {
            // SAFETY: The pointer was allocated by this libwebp and is released exactly once.
            unsafe { (self.library.api.WebPFree)(self.pointer.cast()) };
        }
    }
}

struct OwnedMux(*mut Mux, Arc<LoadedMux>);

impl Drop for OwnedMux {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: The mux was created by this library and is deleted exactly once. The `Arc`
            // keeps the library loaded for the call.
            unsafe { (self.1.api.WebPMuxDelete)(self.0) };
        }
    }
}

pub(crate) fn decode(file: &[u8]) -> Result<RgbaImage> {
    check_decode()?;
    let loaded = loaded_webp().ok_or(FfiError::Missing(DECODE_MISSING))?;
    let (mut width, mut height) = (0, 0);
    // SAFETY: The input is readable for `file.len()` bytes, and both dimension pointers are valid.
    // The returned buffer is owned by libwebp and copied before it is released.
    let pointer =
        unsafe { (loaded.api.WebPDecodeRGBA)(file.as_ptr(), file.len(), &mut width, &mut height) };
    let buffer = Buffer {
        pointer,
        library: loaded,
    };
    let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
        return Err(failure("libwebp returned invalid dimensions"));
    };
    let size = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| failure("the WebP image is too large"))?;
    let bytes = buffer.to_vec(size)?;
    RgbaImage::from_raw(width, height, bytes)
        .ok_or_else(|| failure("libwebp returned an incomplete image"))
}

pub(crate) fn encode_lossless(
    image: &RgbaImage,
    icc: Option<&[u8]>,
    exif: Option<&[u8]>,
    xmp: Option<&[u8]>,
) -> Result<Vec<u8>> {
    check_encode()?;
    let webp = loaded_webp().ok_or(FfiError::Missing(EXPORT_MISSING))?;
    let mux = loaded_mux().ok_or(FfiError::Missing(EXPORT_MISSING))?;
    let (width, height) = image.dimensions();
    let (Ok(width_c), Ok(height_c), Ok(stride)) = (
        c_int::try_from(width),
        c_int::try_from(height),
        c_int::try_from(
            (width as usize)
                .checked_mul(4)
                .ok_or_else(|| failure("image is too large"))?,
        ),
    ) else {
        return Err(failure("image dimensions do not fit libwebp"));
    };
    let mut output = null_mut();
    // SAFETY: The RGBA input has `height` rows of `stride` bytes. The output pointer is valid and
    // is released through `Buffer` after the mux has copied it.
    let size = unsafe {
        (webp.api.WebPEncodeLosslessRGBA)(
            image.as_raw().as_ptr(),
            width_c,
            height_c,
            stride,
            &mut output,
        )
    };
    // Kept alive until the mux has taken its own copy of the encoded pixels.
    let _encoded = Buffer {
        pointer: output,
        library: webp.clone(),
    };
    if output.is_null() || size == 0 {
        return Err(failure("libwebp could not encode the image"));
    }
    let input = WebPData {
        bytes: output,
        size,
    };
    // SAFETY: The mux version function has no requirements. Shifting the packed version gives the
    // ABI expected by `WebPMuxCreateInternal` on this runtime.
    let abi = unsafe { ((mux.api.WebPGetMuxVersion)() >> 8) & 0xffff };
    // SAFETY: `input` is a complete WebP buffer and remains alive for the call. `copy_data = 1`
    // makes the mux take its own copy. The ABI was negotiated with this exact library.
    let mux_pointer = unsafe { (mux.api.WebPMuxCreateInternal)(&input, 1, abi) };
    if mux_pointer.is_null() {
        return Err(failure("libwebpmux could not read the encoded image"));
    }
    let mux = OwnedMux(mux_pointer, mux);
    let chunks: [(&[u8; 5], Option<&[u8]>); 3] =
        [(b"ICCP\0", icc), (b"EXIF\0", exif), (b"XMP \0", xmp)];
    for (tag, data) in chunks {
        let Some(data) = data.filter(|data| !data.is_empty()) else {
            continue;
        };
        let data = WebPData {
            bytes: data.as_ptr(),
            size: data.len(),
        };
        // SAFETY: The tag is a four-character C string, `data` is readable for its length, and
        // `copy_data = 1` lets the mux copy it. The mux is alive and from the same library.
        let status = unsafe { (mux.1.api.WebPMuxSetChunk)(mux.0, tag.as_ptr().cast(), &data, 1) };
        // WEBP_MUX_OK is 1, not 0.
        if status != 1 {
            return Err(failure(format!(
                "libwebpmux could not add metadata: {status}"
            )));
        }
    }
    let mut assembled = WebPData::empty();
    // SAFETY: The mux is valid and `assembled` is writable. The output buffer belongs to libwebp
    // and is copied and released through `Buffer` below.
    let status = unsafe { (mux.1.api.WebPMuxAssemble)(mux.0, &mut assembled) };
    let size = assembled.size;
    let assembled = Buffer {
        pointer: assembled.bytes.cast_mut(),
        library: webp,
    };
    if status != 1 {
        return Err(failure(format!(
            "libwebpmux could not assemble the image: {status}"
        )));
    }
    assembled.to_vec(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_library_name_is_missing() {
        assert!(load_webp(&["libwebp-definitely-not-installed.so"]).is_none());
        assert!(load_mux(&["libwebpmux-definitely-not-installed.so"]).is_none());
    }

    #[test]
    fn a_library_with_the_wrong_interface_is_rejected() {
        // libjxl has none of the WebP symbols, so it cannot serve as either library.
        for name in [
            "libjxl.so.0.11",
            "libjxl.so",
            "libjxl.0.11.dylib",
            "libjxl.dylib",
            "libjxl.dll",
        ] {
            // SAFETY: Loading only runs the library's own initialization.
            if unsafe { Library::new(name) }.is_ok() {
                assert!(load_webp(&[name]).is_none(), "{name} is not libwebp");
                assert!(load_mux(&[name]).is_none(), "{name} is not libwebpmux");
                return;
            }
        }
        // No libjxl on this host; nothing to test.
    }

    #[test]
    fn a_missing_mux_is_distinct_from_a_missing_decoder() {
        let webp = load_webp(WEBP_NAMES);
        let mux = load_mux(MUX_NAMES);
        if webp.is_none() {
            // Nothing to distinguish on a host without libwebp.
            return;
        }
        let without_mux = status_of(webp.as_ref(), None);
        assert!(without_mux.installed && without_mux.decode);
        assert!(!without_mux.mux_installed && !without_mux.encode);
        let complete = status_of(webp.as_ref(), mux.as_ref());
        assert_eq!(complete.encode, mux.is_some());
        let without_decoder = status_of(None, mux.as_ref());
        assert!(!without_decoder.decode && !without_decoder.encode);
    }

    #[test]
    fn rescan_forgets_the_loaded_libraries() {
        let _ = loaded_webp();
        let _ = loaded_mux();
        rescan();
        assert!(
            webp_cache()
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none()
        );
        assert!(
            mux_cache()
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none()
        );
    }
}
