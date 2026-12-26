//! A photo in a HEIC or AVIF file, with everything that belongs to it.

use image::{DynamicImage, GenericImage, GenericImageView, ImageBuffer};

use crate::container::{Container, Kind};
use crate::single::single_picture;
use crate::yuv::Coding;
use crate::{HeifError, hevc, libheif};

const APPLE_GAIN_MAP: &[u8] = b"urn:com:apple:photo:2020:aux:hdrgainmap";
const TRANSPARENCY: [&[u8]; 2] = [
    b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha",
    b"urn:mpeg:hevc:2015:auxid:1",
];

/// More pixels than any camera has. Damaged files must not use all memory.
const MOST_PIXELS: u64 = 1 << 28;

/// Colors and curve of a picture, as the codes in ITU-T H.273.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cicp {
    pub primaries: u16,
    pub transfer: u16,
}

/// A decoded picture. It is not turned upright.
#[derive(Debug, Clone)]
pub struct Decoded {
    pub image: DynamicImage,
    /// Missing if nothing is known. A color profile has priority.
    pub cicp: Option<Cicp>,
}

/// A picture that tells how much brighter each part of the photo can get.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredGainMap {
    id: u32,
    pub format: GainMapFormat,
    /// Turns the picture upright, as the number that EXIF data uses.
    pub orientation: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GainMapFormat {
    /// The description in ISO 21496-1, and the color profile of the brighter photo.
    Iso {
        description: Vec<u8>,
        icc: Option<Vec<u8>>,
        cicp: Option<Cicp>,
    },
    /// The older one of iPhones, with its XMP data.
    Apple { xmp: Option<Vec<u8>> },
}

pub struct HeifPhoto<'a> {
    pub(crate) container: Container<'a>,
}

impl<'a> HeifPhoto<'a> {
    /// Read the structure of a file. This does not decode anything.
    pub fn open(file: &'a [u8]) -> Result<Self, HeifError> {
        let container = Container::parse(file).ok_or(HeifError::Damaged)?;
        Ok(Self { container })
    }

    /// Width and height, before turning the photo upright.
    pub fn size(&self) -> Option<(u32, u32)> {
        let id = self.container.primary();
        let size = self.stored_size(id)?;
        Some(self.crop(id, size).map_or(size, |[_, _, w, h]| (w, h)))
    }

    /// Turns the photo upright, as the number that EXIF data uses. The number in the EXIF data of
    /// the file does not count.
    pub fn orientation(&self) -> u8 {
        self.orientation_of(self.container.primary())
    }

    /// Without the header of the item.
    pub fn exif(&self) -> Option<Vec<u8>> {
        let mut content = self.description(self.container.primary(), |container, id| {
            container.item(id).is_some_and(|item| item.kind == *b"Exif")
        })?;
        // It starts with how many more bytes are before the data.
        let start = content.first_chunk().map(|n| u32::from_be_bytes(*n))?;
        let start = usize::try_from(start).ok()?.checked_add(4)?;
        (start < content.len()).then(|| content.split_off(start))
    }

    pub fn xmp(&self) -> Option<Vec<u8>> {
        self.xmp_of(self.container.primary())
    }

    /// The color profile.
    pub fn icc(&self) -> Option<Vec<u8>> {
        self.icc_of(self.container.primary())
    }

    /// Whether decoding needs [`check_heic_decoder`](crate::check_heic_decoder).
    pub fn is_heic(&self) -> bool {
        self.coding_kind(self.container.primary()) == Some(*b"hvc1")
    }

    /// Whether decoding needs [`check_avif_decoder`](crate::check_avif_decoder).
    pub fn is_avif(&self) -> bool {
        self.coding_kind(self.container.primary()) == Some(*b"av01")
    }

    pub fn decode(&self) -> Result<Decoded, HeifError> {
        let id = self.container.primary();
        let mut photo = self.decode_item(id)?;
        let mut others = self.container.references_to(id, b"auxl").into_iter();
        let transparency = others.find(|id| {
            let kind = self.auxiliary_kind(*id);
            kind.is_some_and(|kind| TRANSPARENCY.contains(&kind))
        });
        if let Some(id) = transparency {
            let alpha = self.decode_item(id)?.image;
            if alpha.dimensions() == photo.image.dimensions() {
                photo.image = with_alpha(&photo.image, &alpha);
            }
        }
        Ok(photo)
    }

    /// Brighter highlights for a high dynamic range, in all formats that the file contains. The
    /// best one is first.
    pub fn gain_maps(&self) -> impl Iterator<Item = StoredGainMap> {
        self.iso_gain_map().into_iter().chain(self.apple_gain_map())
    }

    pub fn decode_gain_map(&self, map: &StoredGainMap) -> Result<DynamicImage, HeifError> {
        Ok(self.decode_item(map.id)?.image)
    }

    fn iso_gain_map(&self) -> Option<StoredGainMap> {
        let photo = self.container.primary();
        let mut items = self.container.items().iter();
        items.find_map(|item| {
            if item.kind != *b"tmap" {
                return None;
            }
            let [base, map] = *self.container.references_from(item.id, b"dimg") else {
                return None;
            };
            let content = self.container.content(item.id)?;
            // The version of the item is before the description.
            let (&0, description) = content.split_first()? else {
                return None;
            };
            (base == photo).then(|| StoredGainMap {
                id: map,
                format: GainMapFormat::Iso {
                    description: description.to_vec(),
                    icc: self.icc_of(item.id),
                    cicp: self.coding_of(item.id).map(Cicp::of),
                },
                orientation: self.orientation_of(map),
            })
        })
    }

    fn apple_gain_map(&self) -> Option<StoredGainMap> {
        let photo = self.container.primary();
        let mut others = self.container.references_to(photo, b"auxl").into_iter();
        let id = others.find(|id| self.auxiliary_kind(*id) == Some(APPLE_GAIN_MAP))?;
        Some(StoredGainMap {
            id,
            format: GainMapFormat::Apple {
                xmp: self.xmp_of(id),
            },
            orientation: self.orientation_of(id),
        })
    }

    fn decode_item(&self, id: u32) -> Result<Decoded, HeifError> {
        let coding = self.coding_of(id);
        let mut result = match self.coding_kind(id).as_ref() {
            Some(b"hvc1") => {
                let file = single_picture(&self.container, id).ok_or(HeifError::Damaged)?;
                Decoded {
                    image: hevc::decode(&file)?,
                    cicp: coding.map(Cicp::of),
                }
            }
            Some(b"av01") => self.decode_av1(id, coding)?,
            Some(kind) => {
                let kind = String::from_utf8_lossy(kind).into_owned();
                return Err(HeifError::Unsupported(kind));
            }
            None => return Err(HeifError::Damaged),
        };
        if let Some([x, y, width, height]) = self.crop(id, result.image.dimensions()) {
            result.image = result.image.crop_imm(x, y, width, height);
        }
        Ok(result)
    }

    /// `coding` is that of the file, which has priority.
    fn decode_av1(&self, id: u32, coding: Option<Coding>) -> Result<Decoded, HeifError> {
        let decode = |id: u32| {
            let file = single_picture(&self.container, id).ok_or(HeifError::Damaged)?;
            let image = libheif::decode_av1(&file)?;
            Ok::<_, HeifError>(Decoded {
                image,
                cicp: coding.map(Cicp::of),
            })
        };
        if self
            .container
            .item(id)
            .is_some_and(|item| item.kind == *b"av01")
        {
            return decode(id);
        }
        let grid = self.grid(id).ok_or(HeifError::Damaged)?;
        let tiles = self.container.references_from(id, b"dimg");
        if tiles.len() != grid.columns as usize * grid.rows as usize {
            return Err(HeifError::Damaged);
        }
        let first = decode(tiles[0])?;
        let (width, height) = first.image.dimensions();
        let is_covered = u64::from(width) * u64::from(grid.columns) >= u64::from(grid.width)
            && u64::from(height) * u64::from(grid.rows) >= u64::from(grid.height);
        if !is_covered {
            return Err(HeifError::Damaged);
        }
        let mut image = DynamicImage::new(grid.width, grid.height, first.image.color());
        let cicp = first.cicp;
        let mut first = Some(first);
        for (index, tile) in (0..).zip(tiles) {
            let (x, y) = (index % grid.columns * width, index / grid.columns * height);
            let tile = match first.take() {
                Some(first) => first.image,
                None => decode(tile)?.image,
            };
            if tile.dimensions() != (width, height) || tile.color() != image.color() {
                return Err(HeifError::Damaged);
            }
            if x < grid.width && y < grid.height {
                let visible = (width.min(grid.width - x), height.min(grid.height - y));
                let tile = tile.crop_imm(0, 0, visible.0, visible.1);
                paste(&mut image, &tile, x, y);
            }
        }
        Ok(Decoded { image, cicp })
    }

    fn grid(&self, id: u32) -> Option<Grid> {
        let content = self.container.content(id)?;
        let &[_, flags, rows, columns, ref size @ ..] = content.as_slice() else {
            return None;
        };
        let number = |index: usize| -> Option<u32> {
            Some(if flags & 1 == 0 {
                u16::from_be_bytes(size.get(index * 2..index * 2 + 2)?.try_into().ok()?).into()
            } else {
                u32::from_be_bytes(size.get(index * 4..index * 4 + 4)?.try_into().ok()?)
            })
        };
        let (width, height) = (number(0)?, number(1)?);
        let pixels = u64::from(width) * u64::from(height);
        (1..=MOST_PIXELS).contains(&pixels).then_some(Grid {
            columns: u32::from(columns) + 1,
            rows: u32::from(rows) + 1,
            width,
            height,
        })
    }

    /// How a picture is compressed. For a grid, that of its first part.
    fn coding_kind(&self, id: u32) -> Option<Kind> {
        let kind = self.container.item(id)?.kind;
        if kind != *b"grid" {
            return Some(kind);
        }
        let part = *self.container.references_from(id, b"dimg").first()?;
        Some(self.container.item(part)?.kind)
    }

    fn auxiliary_kind(&self, id: u32) -> Option<&[u8]> {
        let content = self.container.property(id, b"auxC")?.get(4..)?;
        content.split(|byte| *byte == 0).next()
    }

    fn stored_size(&self, id: u32) -> Option<(u32, u32)> {
        let content = self.container.property(id, b"ispe")?.get(4..12)?;
        let (numbers, _) = content.as_chunks();
        let size = [numbers[0], numbers[1]].map(u32::from_be_bytes);
        (size[0] > 0 && size[1] > 0).then_some((size[0], size[1]))
    }

    /// The visible part: left, top, width, and height. `None` if everything is visible.
    fn crop(&self, id: u32, size: (u32, u32)) -> Option<[u32; 4]> {
        let content = self.container.property(id, b"clap")?;
        let (numbers, _) = content.as_chunks::<4>();
        let numbers: &[[u8; 4]; 8] = numbers.first_chunk()?;
        let fraction = |index: usize| {
            let above = i32::from_be_bytes(numbers[index * 2]);
            let below = i32::from_be_bytes(numbers[index * 2 + 1]);
            (below > 0).then(|| f64::from(above) / f64::from(below))
        };
        // The offset is that of the center.
        let side = |full: u32, length: f64, offset: f64| {
            let start = (f64::from(full) - length) / 2.0 + offset;
            let is_inside = length >= 1.0 && start >= 0.0 && start + length <= f64::from(full);
            is_inside.then_some((start.floor() as u32, length.floor() as u32))
        };
        let (x, width) = side(size.0, fraction(0)?, fraction(2)?)?;
        let (y, height) = side(size.1, fraction(1)?, fraction(3)?)?;
        ((width, height) != size).then_some([x, y, width, height])
    }

    fn orientation_of(&self, id: u32) -> u8 {
        /// The numbers of EXIF, as mirrored and then turned to the right by quarters.
        const NUMBERS: [[u8; 4]; 2] = [[1, 6, 3, 8], [2, 7, 4, 5]];

        let (mut is_mirrored, mut quarters) = (false, 0);
        for (kind, content) in self.container.properties(id) {
            let value = content.first().copied().unwrap_or_default();
            match kind {
                // The file counts to the left.
                b"irot" => quarters = (quarters + 4 - (value & 3)) % 4,
                b"imir" => {
                    is_mirrored = !is_mirrored;
                    // Mirroring reverses what was turned before. Exchanging top and bottom is the
                    // same as exchanging left and right, and half a turn.
                    let half = if value & 1 == 0 { 2 } else { 0 };
                    quarters = (4 - quarters + half) % 4;
                }
                _ => {}
            }
        }
        NUMBERS[usize::from(is_mirrored)][usize::from(quarters)]
    }

    /// The content of an item with metadata about the item `id`.
    fn description(&self, id: u32, is_wanted: impl Fn(&Container, u32) -> bool) -> Option<Vec<u8>> {
        let items = self.container.references_to(id, b"cdsc");
        let item = items
            .into_iter()
            .find(|id| is_wanted(&self.container, *id))?;
        self.container.content(item)
    }

    fn xmp_of(&self, id: u32) -> Option<Vec<u8>> {
        self.description(id, |container, id| {
            container.item(id).is_some_and(|item| {
                item.kind == *b"mime" && item.content_type == b"application/rdf+xml"
            })
        })
    }

    /// Pictures can have two descriptions of their colors.
    fn colors(&self, id: u32) -> impl Iterator<Item = (&Kind, &'a [u8])> {
        let properties = self.container.properties(id);
        properties
            .filter(|(kind, _)| **kind == *b"colr")
            .filter_map(|(_, content)| content.split_first_chunk())
    }

    fn icc_of(&self, id: u32) -> Option<Vec<u8>> {
        let mut colors = self.colors(id);
        colors
            .find_map(|(kind, content)| matches!(kind, b"prof" | b"rICC").then(|| content.to_vec()))
    }

    fn coding_of(&self, id: u32) -> Option<Coding> {
        let find = |id: u32| {
            self.colors(id).find_map(|(kind, content)| {
                let (b"nclx", &[a, b, c, d, e, f, range, ..]) = (kind, content) else {
                    return None;
                };
                Some(Coding {
                    primaries: u16::from_be_bytes([a, b]),
                    transfer: u16::from_be_bytes([c, d]),
                    matrix: u16::from_be_bytes([e, f]),
                    is_full_range: range & 0x80 != 0,
                })
            })
        };
        // Some files describe only the parts of a grid.
        find(id).or_else(|| find(*self.container.references_from(id, b"dimg").first()?))
    }
}

struct Grid {
    columns: u32,
    rows: u32,
    width: u32,
    height: u32,
}

impl Cicp {
    fn of(coding: Coding) -> Self {
        Self {
            primaries: coding.primaries,
            transfer: coding.transfer,
        }
    }
}

/// Both must have the same kind of pixels, and `tile` must fit.
fn paste(image: &mut DynamicImage, tile: &DynamicImage, x: u32, y: u32) {
    use DynamicImage::{ImageLuma8, ImageLuma16, ImageRgb8, ImageRgb16};

    let result = match (image, tile) {
        (ImageLuma8(image), ImageLuma8(tile)) => image.copy_from(tile, x, y),
        (ImageLuma16(image), ImageLuma16(tile)) => image.copy_from(tile, x, y),
        (ImageRgb8(image), ImageRgb8(tile)) => image.copy_from(tile, x, y),
        (ImageRgb16(image), ImageRgb16(tile)) => image.copy_from(tile, x, y),
        _ => Ok(()),
    };
    debug_assert!(result.is_ok());
}

/// `alpha` must have the same size.
fn with_alpha(image: &DynamicImage, alpha: &DynamicImage) -> DynamicImage {
    fn combine<T: image::Primitive>(colors: &[T], alpha: &[T]) -> Vec<T> {
        let (colors, _) = colors.as_chunks::<3>();
        let pixels = colors.iter().zip(alpha);
        pixels.flat_map(|(&[r, g, b], a)| [r, g, b, *a]).collect()
    }

    let (width, height) = image.dimensions();
    let is_small = image.color().bytes_per_pixel() == image.color().channel_count();
    let result = if is_small {
        let pixels = combine(&image.to_rgb8(), &alpha.to_luma8());
        ImageBuffer::from_raw(width, height, pixels).map(DynamicImage::ImageRgba8)
    } else {
        let pixels = combine(&image.to_rgb16(), &alpha.to_luma16());
        ImageBuffer::from_raw(width, height, pixels).map(DynamicImage::ImageRgba16)
    };
    result.unwrap_or_else(|| image.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file with an empty photo that has these properties.
    fn file(properties: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let boxed = |kind: &[u8; 4], content: &[u8]| {
            let size = (content.len() as u32 + 8).to_be_bytes();
            [&size[..], kind, content].concat()
        };
        let list: Vec<u8> = properties.iter().flat_map(|(k, c)| boxed(k, c)).collect();
        let mut uses = vec![0, 0, 0, 0, 0, 0, 0, 1, 0, 1, properties.len() as u8];
        uses.extend(1..=properties.len() as u8);
        let properties = [boxed(b"ipco", &list), boxed(b"ipma", &uses)].concat();
        let info = boxed(b"infe", b"\x02\0\0\0\0\x01\0\0av01\0");
        let meta = [
            b"\0\0\0\0".to_vec(),
            boxed(b"pitm", &[0, 0, 0, 0, 0, 1]),
            boxed(b"iinf", &[&[0, 0, 0, 0, 0, 1][..], &info].concat()),
            boxed(b"iloc", &[0; 8]),
            boxed(b"iprp", &properties),
        ];
        [
            boxed(b"ftyp", b"avif\0\0\0\0"),
            boxed(b"meta", &meta.concat()),
        ]
        .concat()
    }

    #[test]
    fn test_turns_and_mirrors_become_one_orientation() {
        let orientation = |properties: &[(&[u8; 4], &[u8])]| {
            HeifPhoto::open(&file(properties)).unwrap().orientation()
        };
        // The file counts quarters to the left, and EXIF describes how to turn it to the right.
        assert_eq!(orientation(&[]), 1);
        for (quarters, expected) in [(0, 1), (1, 8), (2, 3), (3, 6)] {
            assert_eq!(orientation(&[(b"irot", &[quarters])]), expected);
        }
        // Top and bottom, then left and right.
        assert_eq!(orientation(&[(b"imir", &[0])]), 4);
        assert_eq!(orientation(&[(b"imir", &[1])]), 2);
        // Their order matters.
        assert_eq!(orientation(&[(b"irot", &[3]), (b"imir", &[1])]), 5);
        assert_eq!(orientation(&[(b"imir", &[1]), (b"irot", &[3])]), 7);
        assert_eq!(orientation(&[(b"imir", &[1]), (b"imir", &[0])]), 3);
    }

    #[test]
    fn test_only_the_visible_part_counts() {
        let numbers = |values: &[i32]| -> Vec<u8> {
            values
                .iter()
                .flat_map(|value| value.to_be_bytes())
                .collect()
        };
        let size = numbers(&[0, 100, 80]);
        let size_with = |crop: &[u8]| {
            let file = file(&[(b"ispe", &size), (b"clap", crop)]);
            let photo = HeifPhoto::open(&file).unwrap();
            (photo.size(), photo.crop(1, (100, 80)))
        };
        // 60×40 pixels, 10 to the left of the center and 5 below it.
        assert_eq!(
            size_with(&numbers(&[60, 1, 40, 1, -10, 1, 5, 1])),
            (Some((60, 40)), Some([10, 25, 60, 40]))
        );
        // Outside of the photo, and not a number.
        for wrong in [[60, 1, 40, 1, -30, 1, 0, 1], [60, 0, 40, 1, 0, 1, 0, 1]] {
            assert_eq!(size_with(&numbers(&wrong)), (Some((100, 80)), None));
        }
    }

    #[test]
    fn test_pictures_without_content_are_damaged() {
        let file = file(&[]);
        let result = HeifPhoto::open(&file).unwrap().decode();
        assert_eq!(result.unwrap_err(), HeifError::Damaged);
    }
}
