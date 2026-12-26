//! Decodes HEVC and AV1 pictures and encodes AV1 with libheif, which is loaded when needed.
//! The public functions are safe wrappers; all library calls and buffer ownership stay here.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{null, null_mut};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use image::{DynamicImage, ImageBuffer, RgbaImage};
use libloading::Library;

use crate::HeifError;

#[cfg(target_os = "linux")]
const LIBRARY_NAMES: &[&str] = &["libheif.so.1", "libheif.so"];
#[cfg(target_os = "macos")]
const LIBRARY_NAMES: &[&str] = &[
    "libheif.1.dylib",
    "libheif.dylib",
    "/opt/homebrew/lib/libheif.dylib",
    "/usr/local/lib/libheif.dylib",
];
#[cfg(target_os = "windows")]
const LIBRARY_NAMES: &[&str] = &["libheif.dll", "heif.dll"];
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
const LIBRARY_NAMES: &[&str] = &[];

pub const HEIC_DECODE_MISSING: &str = "HEIC photos need libheif with a decoder for HEVC. On Fedora, install \
    libheif-freeworld from RPM Fusion; on Ubuntu and Debian, libheif1 and \
    libheif-plugin-libde265. Then restart the app";
#[cfg(target_os = "linux")]
pub const AVIF_DECODE_MISSING: &str = "AVIF photos need libheif with an AV1 decoder. Install libheif and \
    its AV1 decoder plugin (package names differ by distribution). Then restart the app";
#[cfg(not(target_os = "linux"))]
pub const AVIF_DECODE_MISSING: &str = "AVIF photos need libheif with an AV1 decoder installed. Then restart \
    the app";

/// Types whose content is only known to the library.
#[repr(C)]
struct Context {
    _private: [u8; 0],
}

#[repr(C)]
struct Handle {
    _private: [u8; 0],
}

#[repr(C)]
struct Image {
    _private: [u8; 0],
}

#[repr(C)]
struct Encoder {
    _private: [u8; 0],
}

#[repr(C)]
struct Status {
    code: c_int,
    detail: c_int,
    /// Belongs to the library.
    message: *const c_char,
}

type Write = unsafe extern "C" fn(*const Context, *const c_void, usize, *mut c_void) -> Status;

#[repr(C)]
struct Writer {
    version: c_int,
    write: Option<Write>,
}

const HEVC: c_int = 1;
const AV1: c_int = 4;
const COLORSPACE_RGB: c_int = 1;
const CHROMA_RGB_8: c_int = 10;
const CHROMA_RGBA_8: c_int = 11;
/// Two bytes per number, the lower one first.
const CHROMA_RGB_16: c_int = 14;
const CHANNEL_ALL: c_int = 10;
const UNSUPPORTED_CODEC: c_int = 3000;

macro_rules! functions {
    ($($name:ident($($argument:ty),*) $(-> $result:ty)?;)*) => {
        /// The functions of the library. They exist since version 1.13. Fields keep the C names,
        /// including the capital letters in `heif_context_add_XMP_metadata`.
        #[allow(non_snake_case)]
        struct Api {
            $($name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)*
        }

        impl Api {
            /// # Safety
            ///
            /// `library` must be libheif with the interface of version 1, and must stay loaded as
            /// long as the functions are used.
            unsafe fn new(library: &Library) -> Result<Self, libloading::Error> {
                Ok(Self {
                    // SAFETY: the caller promises that the functions have these types.
                    $($name: unsafe {
                        *library.get(concat!(stringify!($name), "\0").as_bytes())?
                    },)*
                })
            }
        }
    };
}

functions! {
    heif_init(*mut c_void) -> Status;
    heif_get_version() -> *const c_char;
    heif_have_decoder_for_format(c_int) -> c_int;
    heif_have_encoder_for_format(c_int) -> c_int;
    heif_context_alloc() -> *mut Context;
    heif_context_free(*mut Context);
    heif_context_read_from_memory_without_copy(
        *mut Context, *const c_void, usize, *const c_void
    ) -> Status;
    heif_context_get_primary_image_handle(*mut Context, *mut *mut Handle) -> Status;
    heif_context_get_encoder_for_format(*mut Context, c_int, *mut *mut Encoder) -> Status;
    heif_context_encode_image(
        *mut Context, *const Image, *const Encoder, *const c_void, *mut *mut Handle
    ) -> Status;
    heif_context_add_exif_metadata(*mut Context, *mut Handle, *const c_void, c_int) -> Status;
    heif_context_add_XMP_metadata(*mut Context, *mut Handle, *const c_void, c_int) -> Status;
    heif_context_write(*mut Context, *const Writer, *mut c_void) -> Status;
    heif_image_handle_release(*const Handle);
    heif_image_handle_get_luma_bits_per_pixel(*const Handle) -> c_int;
    heif_decode_image(*const Handle, *mut *mut Image, c_int, c_int, *const c_void) -> Status;
    heif_encoder_release(*const Encoder);
    heif_encoder_set_lossy_quality(*mut Encoder, c_int) -> Status;
    heif_image_create(c_int, c_int, c_int, c_int, *mut *mut Image) -> Status;
    heif_image_add_plane(*mut Image, c_int, c_int, c_int, c_int) -> Status;
    heif_image_set_raw_color_profile(*mut Image, *const c_char, *const u8, c_int) -> Status;
    heif_image_release(*const Image);
    heif_image_get_width(*const Image, c_int) -> c_int;
    heif_image_get_height(*const Image, c_int) -> c_int;
    heif_image_get_bits_per_pixel_range(*const Image, c_int) -> c_int;
    heif_image_get_plane_readonly(*const Image, c_int, *mut c_int) -> *const u8;
    heif_image_get_plane(*mut Image, c_int, *mut c_int) -> *mut u8;
}

struct Loaded {
    api: Api,
    version: String,
    _library: Library,
}

/// The library stays loaded, because loading it takes time. The outer `None` means that loading
/// has not been tried since the last rescan; the inner one is the cached result.
type Cache = Option<Arc<Loaded>>;

fn cache() -> &'static RwLock<Option<Cache>> {
    static LOADED: OnceLock<RwLock<Option<Cache>>> = OnceLock::new();
    LOADED.get_or_init(|| RwLock::new(None))
}

fn load_library() -> Option<Loaded> {
    for &name in LIBRARY_NAMES {
        // SAFETY: Loading the library only runs its own preparations, which have no requirements.
        let library = match unsafe { Library::new(name) } {
            Ok(library) => library,
            Err(error) => {
                tracing::info!(library = name, %error, "libheif is not available");
                continue;
            }
        };
        // SAFETY: The names and signatures are the stable C interface of libheif version 1. The
        // library is kept together with the functions in `Loaded`.
        let api = match unsafe { Api::new(&library) } {
            Ok(api) => api,
            Err(error) => {
                tracing::warn!(library = name, %error, "libheif is too old");
                continue;
            }
        };
        // SAFETY: Null stands for the usual parameters. This also loads its codecs.
        let status = unsafe { (api.heif_init)(null_mut()) };
        if status.code != 0 {
            tracing::warn!(
                library = name,
                code = status.code,
                "libheif could not start"
            );
            continue;
        }
        // SAFETY: The returned string belongs to the library and remains valid while it is loaded.
        let version = unsafe { (api.heif_get_version)() };
        let version = if version.is_null() {
            "unknown".to_string()
        } else {
            // SAFETY: A non-null version is a zero-terminated string owned by the library.
            unsafe { CStr::from_ptr(version) }
                .to_string_lossy()
                .into_owned()
        };
        return Some(Loaded {
            api,
            version,
            _library: library,
        });
    }
    None
}

fn loaded() -> Option<Arc<Loaded>> {
    let cache = cache();
    let cached = cache.read().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some(loaded) = cached {
        return loaded;
    }
    let loaded = load_library().map(Arc::new);
    *cache.write().unwrap_or_else(PoisonError::into_inner) = Some(loaded.clone());
    loaded
}

/// Forget the loaded library and its capabilities, so the next call detects them again.
pub fn rescan() {
    *cache().write().unwrap_or_else(PoisonError::into_inner) = None;
}

/// The installed library and the operations its plugins provide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibheifStatus {
    pub installed: bool,
    pub version: String,
    pub heic_decode: bool,
    pub avif_decode: bool,
    pub avif_encode: bool,
}

pub fn status() -> LibheifStatus {
    let loaded = loaded();
    let Some(loaded) = loaded else {
        return LibheifStatus {
            installed: false,
            version: "Not installed".to_string(),
            heic_decode: false,
            avif_decode: false,
            avif_encode: false,
        };
    };
    let api = &loaded.api;
    // SAFETY: The library is initialized and stays loaded through `loaded`. These functions have
    // no pointer arguments or other requirements after `heif_init`.
    unsafe {
        LibheifStatus {
            installed: true,
            version: loaded.version.clone(),
            heic_decode: (api.heif_have_decoder_for_format)(HEVC) != 0,
            avif_decode: (api.heif_have_decoder_for_format)(AV1) != 0,
            avif_encode: (api.heif_have_encoder_for_format)(AV1) != 0,
        }
    }
}

fn missing(format: c_int) -> HeifError {
    if format == AV1 {
        HeifError::MissingAv1Decoder(AVIF_DECODE_MISSING)
    } else {
        HeifError::MissingDecoder(HEIC_DECODE_MISSING)
    }
}

fn check_status(status: &Status, format: c_int) -> Result<(), HeifError> {
    if status.code == 0 {
        return Ok(());
    }
    if status.detail == UNSUPPORTED_CODEC {
        return Err(missing(format));
    }
    if status.message.is_null() {
        return Err(HeifError::Decoder(format!("libheif error {}", status.code)));
    }
    // SAFETY: The message is a text that ends with zero, and exists until the next call.
    let message = unsafe { CStr::from_ptr(status.message) };
    Err(HeifError::Decoder(message.to_string_lossy().into_owned()))
}

fn api(format: c_int) -> Result<Arc<Loaded>, HeifError> {
    let loaded = loaded().ok_or_else(|| missing(format))?;
    // SAFETY: The function has no requirements after `heif_init`.
    if unsafe { (loaded.api.heif_have_decoder_for_format)(format) } == 0 {
        return Err(missing(format));
    }
    Ok(loaded)
}

fn encoder() -> Result<Arc<Loaded>, HeifError> {
    let loaded = loaded().ok_or_else(|| {
        HeifError::Unsupported("libheif with an AV1 encoder is not installed".to_string())
    })?;
    // SAFETY: The function has no requirements after `heif_init`.
    if unsafe { (loaded.api.heif_have_encoder_for_format)(AV1) } == 0 {
        return Err(HeifError::Unsupported(
            "libheif has no AV1 encoder".to_string(),
        ));
    }
    Ok(loaded)
}

pub fn check() -> Result<(), HeifError> {
    api(HEVC).map(|_| ())
}

pub fn check_av1() -> Result<(), HeifError> {
    api(AV1).map(|_| ())
}

/// Calls a function for an object when it is dropped.
struct Owned<T> {
    object: *mut T,
    free: unsafe extern "C" fn(*const T),
}

impl<T> Drop for Owned<T> {
    fn drop(&mut self) {
        if !self.object.is_null() {
            // SAFETY: The object is from the library, and not used afterwards. `Loaded` outlives
            // every object in the decode and encode functions.
            unsafe { (self.free)(self.object) };
        }
    }
}

struct OwnedContext(*mut Context, Arc<Loaded>);

impl Drop for OwnedContext {
    fn drop(&mut self) {
        // SAFETY: The context is from the library, and not used afterwards. Null is allowed. The
        // `Arc` keeps the library and function pointer alive for this call.
        unsafe { (self.1.api.heif_context_free)(self.0) };
    }
}

/// Decode the main picture of `file`, with 16 bits per channel if it has more than 8.
pub fn decode(file: &[u8]) -> Result<DynamicImage, HeifError> {
    decode_with(HEVC, file)
}

/// Decode one AV1 picture or tile of `file`.
pub fn decode_av1(file: &[u8]) -> Result<DynamicImage, HeifError> {
    decode_with(AV1, file)
}

fn decode_with(format: c_int, file: &[u8]) -> Result<DynamicImage, HeifError> {
    let loaded = api(format)?;
    let api = &loaded.api;
    // SAFETY: All pointers are from the library or valid during the calls. The file, context, and
    // `Loaded` exist longer than what is made from them.
    unsafe {
        let context = OwnedContext((api.heif_context_alloc)(), loaded.clone());
        if context.0.is_null() {
            return Err(HeifError::Decoder("out of memory".to_string()));
        }
        let read = api.heif_context_read_from_memory_without_copy;
        check_status(
            &read(context.0, file.as_ptr().cast(), file.len(), null()),
            format,
        )?;

        let mut handle = Owned {
            object: null_mut(),
            free: api.heif_image_handle_release,
        };
        let get = api.heif_context_get_primary_image_handle;
        check_status(&get(context.0, &raw mut handle.object), format)?;

        let is_large = (api.heif_image_handle_get_luma_bits_per_pixel)(handle.object) > 8;
        let chroma = if is_large {
            CHROMA_RGB_16
        } else {
            CHROMA_RGB_8
        };
        let mut image = Owned {
            object: null_mut(),
            free: api.heif_image_release,
        };
        check_status(
            &(api.heif_decode_image)(
                handle.object,
                &raw mut image.object,
                COLORSPACE_RGB,
                chroma,
                null(),
            ),
            format,
        )?;
        copy(api, image.object, is_large)
    }
}

/// Metadata to attach to one AVIF picture.
#[derive(Debug, Default, Clone, Copy)]
pub struct Av1Metadata<'a> {
    pub exif: Option<&'a [u8]>,
    pub xmp: Option<&'a [u8]>,
    pub icc: Option<&'a [u8]>,
}

/// Encode an 8-bit RGBA image as one AVIF picture without additional metadata.
pub fn encode_av1(rgba: &RgbaImage, quality: u8) -> Result<Vec<u8>, HeifError> {
    encode_av1_with_metadata(rgba, quality, Av1Metadata::default())
}

/// Encode an 8-bit RGBA image as one AVIF picture, with metadata attached by libheif.
pub fn encode_av1_with_metadata(
    rgba: &RgbaImage,
    quality: u8,
    metadata: Av1Metadata<'_>,
) -> Result<Vec<u8>, HeifError> {
    let loaded = encoder()?;
    let api = &loaded.api;
    let (width, height) = rgba.dimensions();
    let (Ok(width_c), Ok(height_c)) = (c_int::try_from(width), c_int::try_from(height)) else {
        return Err(HeifError::Damaged);
    };
    let (width, height) = (width as usize, height as usize);
    let row_bytes = width.checked_mul(4).ok_or(HeifError::Damaged)?;
    // SAFETY: All objects come from this library. Their pointers are valid for each call, and
    // `Loaded` stays alive until every object has been released.
    unsafe {
        let context = OwnedContext((api.heif_context_alloc)(), loaded.clone());
        if context.0.is_null() {
            return Err(HeifError::Decoder("out of memory".to_string()));
        }
        let mut encoder = Owned {
            object: null_mut(),
            free: api.heif_encoder_release,
        };
        check_status(
            &(api.heif_context_get_encoder_for_format)(context.0, AV1, &raw mut encoder.object),
            AV1,
        )?;
        check_status(
            &(api.heif_encoder_set_lossy_quality)(encoder.object, c_int::from(quality)),
            AV1,
        )?;

        let mut image = Owned {
            object: null_mut(),
            free: api.heif_image_release,
        };
        check_status(
            &(api.heif_image_create)(
                width_c,
                height_c,
                COLORSPACE_RGB,
                CHROMA_RGBA_8,
                &raw mut image.object,
            ),
            AV1,
        )?;
        check_status(
            &(api.heif_image_add_plane)(image.object, CHANNEL_ALL, width_c, height_c, 8),
            AV1,
        )?;
        if let Some(icc) = metadata.icc {
            let size = c_int::try_from(icc.len()).map_err(|_| HeifError::Damaged)?;
            check_status(
                &(api.heif_image_set_raw_color_profile)(
                    image.object,
                    c"prof".as_ptr().cast(),
                    icc.as_ptr(),
                    size,
                ),
                AV1,
            )?;
        }
        let mut stride = 0;
        let plane = (api.heif_image_get_plane)(image.object, CHANNEL_ALL, &raw mut stride);
        let Ok(stride) = usize::try_from(stride) else {
            return Err(HeifError::Damaged);
        };
        if plane.is_null() || stride < row_bytes || height == 0 {
            return Err(HeifError::Damaged);
        }
        for y in 0..height {
            let source = &rgba.as_raw()[y * row_bytes..(y + 1) * row_bytes];
            // SAFETY: The plane has `height` rows of at least `stride` bytes. Each target row is
            // disjoint and valid for `row_bytes`, and the source has the same length.
            let target = std::slice::from_raw_parts_mut(plane.add(y * stride), row_bytes);
            target.copy_from_slice(source);
        }
        let mut handle = Owned {
            object: null_mut(),
            free: api.heif_image_handle_release,
        };
        check_status(
            &(api.heif_context_encode_image)(
                context.0,
                image.object,
                encoder.object,
                null(),
                &raw mut handle.object,
            ),
            AV1,
        )?;
        if let Some(exif) = metadata.exif {
            let size = c_int::try_from(exif.len()).map_err(|_| HeifError::Damaged)?;
            check_status(
                &(api.heif_context_add_exif_metadata)(
                    context.0,
                    handle.object,
                    exif.as_ptr().cast(),
                    size,
                ),
                AV1,
            )?;
        }
        if let Some(xmp) = metadata.xmp {
            let size = c_int::try_from(xmp.len()).map_err(|_| HeifError::Damaged)?;
            check_status(
                &(api.heif_context_add_XMP_metadata)(
                    context.0,
                    handle.object,
                    xmp.as_ptr().cast(),
                    size,
                ),
                AV1,
            )?;
        }

        let mut output = Vec::new();
        let writer = Writer {
            version: 1,
            write: Some(write_memory),
        };
        check_status(
            &(api.heif_context_write)(context.0, &writer, (&raw mut output).cast()),
            AV1,
        )?;
        Ok(output)
    }
}

/// Appends writer data to the vector in `userdata`. Panics and invalid pointers become an error
/// status instead of unwinding through the C stack.
unsafe extern "C" fn write_memory(
    _context: *const Context,
    data: *const c_void,
    size: usize,
    userdata: *mut c_void,
) -> Status {
    let ok = catch_unwind(AssertUnwindSafe(|| {
        if userdata.is_null() || data.is_null() && size > 0 {
            return false;
        }
        if size == 0 {
            return true;
        }
        // SAFETY: The caller passes a live vector as userdata and a readable buffer of `size`
        // bytes. Both remain valid for this callback, and the vector is not used concurrently.
        let output = unsafe { &mut *userdata.cast::<Vec<u8>>() };
        // SAFETY: See above. A null data pointer with nonzero size was rejected.
        let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size) };
        output.extend_from_slice(bytes);
        true
    }));
    if ok.unwrap_or(false) {
        Status {
            code: 0,
            detail: 0,
            message: null(),
        }
    } else {
        Status {
            code: 1,
            detail: 0,
            message: null(),
        }
    }
}

/// # Safety
///
/// `image` must be a decoded image of the library, with all channels in one plane. They must have
/// 2 bytes if it `is_large`, and otherwise 1.
unsafe fn copy(api: &Api, image: *const Image, is_large: bool) -> Result<DynamicImage, HeifError> {
    let mut stride = 0;
    // SAFETY: The caller promises that the image is valid.
    let (width, height, bits, pixels) = unsafe {
        (
            (api.heif_image_get_width)(image, CHANNEL_ALL),
            (api.heif_image_get_height)(image, CHANNEL_ALL),
            (api.heif_image_get_bits_per_pixel_range)(image, CHANNEL_ALL),
            (api.heif_image_get_plane_readonly)(image, CHANNEL_ALL, &raw mut stride),
        )
    };
    let (Ok(width), Ok(height), Ok(stride)) = (
        u32::try_from(width),
        u32::try_from(height),
        usize::try_from(stride),
    ) else {
        return Err(HeifError::Damaged);
    };
    let length = width as usize * 3 * if is_large { 2 } else { 1 };
    if pixels.is_null() || stride < length || height == 0 {
        return Err(HeifError::Damaged);
    }
    let rows = (0..height as usize).map(|y| {
        // SAFETY: The plane has `height` rows with `stride` bytes between them, which are at least
        // as long as the pixels. They exist as long as the image.
        unsafe { std::slice::from_raw_parts(pixels.add(y * stride), length) }
    });
    let image = if is_large {
        if !(9..=16).contains(&bits) {
            return Err(HeifError::Damaged);
        }
        let highest = (1_u32 << bits) - 1;
        let mut numbers = Vec::with_capacity(width as usize * 3 * height as usize);
        for row in rows {
            let (row, _) = row.as_chunks();
            numbers.extend(row.iter().map(|bytes| {
                let number = u32::from(u16::from_le_bytes(*bytes)).min(highest);
                ((number * 65535 + highest / 2) / highest) as u16
            }));
        }
        ImageBuffer::from_raw(width, height, numbers).map(DynamicImage::ImageRgb16)
    } else {
        let mut numbers = Vec::with_capacity(length * height as usize);
        rows.for_each(|row| numbers.extend_from_slice(row));
        ImageBuffer::from_raw(width, height, numbers).map(DynamicImage::ImageRgb8)
    };
    image.ok_or(HeifError::Damaged)
}

#[cfg(test)]
mod tests {
    use image::{Rgba, RgbaImage};

    use super::*;

    #[test]
    fn capability_flags_require_an_installed_library() {
        let status = status();
        let has_capability = status.heic_decode || status.avif_decode || status.avif_encode;
        assert!(!has_capability || status.installed);
        if status.installed {
            assert!(!status.version.is_empty());
        }
    }

    #[test]
    fn av1_roundtrip_when_the_provider_has_an_encoder() {
        let status = status();
        if !status.avif_encode {
            // Provider-specific tests run where the plugin is installed. Missing-provider behavior
            // is tested independently through the registry's injected probes.
            return;
        }
        let image = RgbaImage::from_pixel(16, 12, Rgba([20, 40, 60, 255]));
        let encoded = encode_av1(&image, 80).unwrap();
        assert_eq!(encoded.get(4..12), Some(&b"ftypavif"[..]));
        if status.avif_decode {
            let decoded = decode_av1(&encoded).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (16, 12));
        }
    }

    #[test]
    fn av1_metadata_survives_the_system_encoder() {
        if !status().avif_encode {
            return;
        }
        let image = RgbaImage::from_pixel(16, 12, Rgba([20, 40, 60, 255]));
        let exif = b"II*\0\x08\0\0\0";
        let xmp = b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"></x:xmpmeta>";
        let icc = b"test-profile";
        let encoded = encode_av1_with_metadata(
            &image,
            80,
            Av1Metadata {
                exif: Some(exif),
                xmp: Some(xmp),
                icc: Some(icc),
            },
        )
        .unwrap();
        let photo = crate::HeifPhoto::open(&encoded).unwrap();
        assert_eq!(photo.exif().as_deref(), Some(&exif[..]));
        assert_eq!(photo.xmp().as_deref(), Some(&xmp[..]));
        assert_eq!(photo.icc().as_deref(), Some(&icc[..]));
    }
}
