//! The meaning of color numbers stored by HEIC and AVIF (ITU-T H.273).

/// The meaning of the numbers in a picture, as the codes in ITU-T H.273.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Coding {
    pub primaries: u16,
    pub transfer: u16,
    pub matrix: u16,
    /// Whether all numbers are used. Video leaves some out at both ends.
    pub is_full_range: bool,
}
