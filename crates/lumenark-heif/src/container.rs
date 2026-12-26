//! The structure of HEIF files (ISO/IEC 23008-12), which HEIC and AVIF have in common.
//!
//! A file contains numbered items, such as pictures and metadata, properties of these items, and
//! references between them. Only what photos need is read.

use std::ops::Range;

/// More than any camera writes. Damaged files must not use much time or memory.
const MOST_ITEMS: usize = 4096;
const MOST_PROPERTIES: usize = 16384;
const MOST_EXTENTS: usize = 65536;

/// Four letters that say what something is.
pub type Kind = [u8; 4];

#[derive(Debug, Clone, Default)]
pub struct Item {
    pub id: u32,
    pub kind: Kind,
    /// Only for items with the kind `mime`.
    pub content_type: Vec<u8>,
    /// Where its content is in the file.
    extents: Vec<Range<usize>>,
    /// Numbers of properties, in the order in which they apply.
    properties: Vec<usize>,
}

#[derive(Debug, Clone)]
struct Property {
    kind: Kind,
    content: Range<usize>,
}

#[derive(Debug, Clone)]
struct Reference {
    kind: Kind,
    from: u32,
    to: Vec<u32>,
}

/// The parsed structure of a file.
#[derive(Debug, Clone)]
pub struct Container<'a> {
    file: &'a [u8],
    ftyp: Range<usize>,
    primary: u32,
    items: Vec<Item>,
    properties: Vec<Property>,
    references: Vec<Reference>,
}

/// Reads numbers one after another. Everything returns `None` at the end.
#[derive(Clone)]
struct Reader<'a> {
    file: &'a [u8],
    range: Range<usize>,
}

impl<'a> Reader<'a> {
    fn new(file: &'a [u8], range: Range<usize>) -> Self {
        Self { file, range }
    }

    fn skip(&mut self, count: usize) -> Option<Range<usize>> {
        let end = self.range.start.checked_add(count)?;
        if end > self.range.end || end > self.file.len() {
            return None;
        }
        let skipped = self.range.start..end;
        self.range.start = end;
        Some(skipped)
    }

    /// A number with up to 8 bytes.
    fn number(&mut self, bytes: usize) -> Option<u64> {
        let range = self.skip(bytes)?;
        let bytes = &self.file[range];
        Some(
            bytes
                .iter()
                .fold(0, |sum, byte| sum << 8 | u64::from(*byte)),
        )
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.number(1)? as u8)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(self.number(2)? as u16)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(self.number(4)? as u32)
    }

    fn kind(&mut self) -> Option<Kind> {
        self.file[self.skip(4)?].try_into().ok()
    }

    /// Version and flags at the start of many boxes.
    fn version(&mut self) -> Option<(u8, u32)> {
        let number = self.u32()?;
        Some(((number >> 24) as u8, number & 0xff_ffff))
    }

    /// Text that ends with a zero.
    fn text(&mut self) -> Option<&'a [u8]> {
        let rest = self.file.get(self.range.clone())?;
        let length = rest.iter().position(|byte| *byte == 0)?;
        self.skip(length + 1)?;
        Some(&rest[..length])
    }

    /// The next box: its kind and content.
    fn next_box(&mut self) -> Option<(Kind, Range<usize>)> {
        let start = self.range.start;
        let size = self.u32()?;
        let kind = self.kind()?;
        let size = match size {
            // Until the end of the file.
            0 => self.range.end - start,
            1 => usize::try_from(self.number(8)?).ok()?,
            size => size as usize,
        };
        let content = size.checked_sub(self.range.start - start)?;
        Some((kind, self.skip(content)?))
    }

    fn find_box(mut self, wanted: &Kind) -> Option<Range<usize>> {
        while let Some((kind, content)) = self.next_box() {
            if kind == *wanted {
                return Some(content);
            }
        }
        None
    }
}

/// Whether a file starts like a HEIF file. More is only known after reading it.
pub fn is_heif(start: &[u8]) -> bool {
    const BRANDS: [&Kind; 14] = [
        b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"mif1", b"mif2", b"mif3", b"msf1",
        b"avif", b"avis", b"heif", b"MiHE",
    ];

    let Some((b"ftyp", brands)) = start.get(4..).and_then(|rest| rest.split_first_chunk()) else {
        return false;
    };
    let size = start
        .first_chunk()
        .map_or(0, |size| u32::from_be_bytes(*size));
    let brands = &brands[..brands.len().min((size as usize).saturating_sub(8))];
    let (brands, _) = brands.as_chunks::<4>();
    brands.iter().any(|brand| BRANDS.contains(&brand))
}

impl<'a> Container<'a> {
    /// `None` if the file is damaged or something else.
    pub fn parse(file: &'a [u8]) -> Option<Self> {
        if !is_heif(file) {
            return None;
        }
        let reader = Reader::new(file, 0..file.len());
        let ftyp = reader.clone().find_box(b"ftyp")?;
        let mut meta = Reader::new(file, reader.find_box(b"meta")?);
        meta.version()?;
        let part = |kind| Some(Reader::new(file, meta.clone().find_box(kind)?));

        let mut primary = part(b"pitm")?;
        let (version, _) = primary.version()?;
        let mut container = Self {
            file,
            ftyp,
            primary: primary.number(if version == 0 { 2 } else { 4 })? as u32,
            items: items(part(b"iinf")?)?,
            properties: Vec::new(),
            references: part(b"iref").and_then(references).unwrap_or_default(),
        };
        let inside = meta.clone().find_box(b"idat");
        container.locate(part(b"iloc")?, inside)?;
        container.read_properties(part(b"iprp")?)?;
        container.item(container.primary)?;
        Some(container)
    }

    /// The major brand, minor version, and compatible brands.
    pub fn ftyp(&self) -> &'a [u8] {
        &self.file[self.ftyp.clone()]
    }

    /// The photo itself.
    pub fn primary(&self) -> u32 {
        self.primary
    }

    pub fn item(&self, id: u32) -> Option<&Item> {
        self.items.iter().find(|item| item.id == id)
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// The content of an item.
    pub fn content(&self, id: u32) -> Option<Vec<u8>> {
        let extents = &self.item(id)?.extents;
        // Parts can overlap in damaged files.
        let length: usize = extents.iter().map(Range::len).sum();
        if extents.is_empty() || length > self.file.len() {
            return None;
        }
        let parts: Option<Vec<_>> = extents.iter().map(|r| self.file.get(r.clone())).collect();
        Some(parts?.concat())
    }

    /// Properties of an item in the order in which they apply.
    pub fn properties(&self, id: u32) -> impl Iterator<Item = (&Kind, &'a [u8])> {
        let numbers = self.item(id).map(|item| item.properties.as_slice());
        numbers.unwrap_or_default().iter().filter_map(|number| {
            let property = self.properties.get(*number)?;
            Some((&property.kind, &self.file[property.content.clone()]))
        })
    }

    pub fn property(&self, id: u32, wanted: &Kind) -> Option<&'a [u8]> {
        let mut properties = self.properties(id);
        properties.find_map(|(kind, content)| (kind == wanted).then_some(content))
    }

    /// The items that `from` refers to.
    pub fn references_from(&self, from: u32, kind: &Kind) -> Vec<u32> {
        let references = self.references.iter();
        references
            .filter(|reference| reference.from == from && reference.kind == *kind)
            .flat_map(|reference| reference.to.iter().copied())
            .collect()
    }

    /// The items that refer to `to`.
    pub fn references_to(&self, to: u32, kind: &Kind) -> Vec<u32> {
        let references = self.references.iter();
        references
            .filter(|reference| reference.kind == *kind && reference.to.contains(&to))
            .map(|reference| reference.from)
            .collect()
    }

    /// Read where the content of all items is. `inside` is the part of the structure that can
    /// contain some.
    fn locate(&mut self, mut reader: Reader, inside: Option<Range<usize>>) -> Option<()> {
        let (version, _) = reader.version()?;
        let sizes = reader.u16()?;
        let size = |shift: u16| usize::from(sizes >> shift & 15);
        let [offset_size, length_size, base_size, index_size] = [12, 8, 4, 0].map(size);
        let index_size = if version == 0 { 0 } else { index_size };
        if [offset_size, length_size, base_size, index_size]
            .iter()
            .any(|size| *size > 8)
        {
            return None;
        }
        let id_size = if version < 2 { 2 } else { 4 };
        let count = reader.number(id_size)?;
        let mut all_extents = 0;
        for _ in 0..count.min(MOST_ITEMS as u64) {
            let id = reader.number(id_size)? as u32;
            let method = if version == 0 { 0 } else { reader.u16()? & 15 };
            let is_here = reader.u16()? == 0;
            let base = reader.number(base_size)?;
            let start = match (method, &inside) {
                (0, _) => 0,
                (1, Some(inside)) => inside.start,
                // Parts of other items, which no photo needs.
                _ => usize::MAX,
            };
            let mut extents = Vec::new();
            let parts = reader.u16()?;
            all_extents += usize::from(parts);
            if all_extents > MOST_EXTENTS {
                return None;
            }
            for _ in 0..parts {
                reader.skip(index_size)?;
                let offset = base.checked_add(reader.number(offset_size)?)?;
                let length = usize::try_from(reader.number(length_size)?).ok()?;
                let Some(start) = start.checked_add(usize::try_from(offset).ok()?) else {
                    continue;
                };
                let end = if length == 0 {
                    self.file.len()
                } else {
                    start.checked_add(length)?
                };
                if start <= end {
                    extents.push(start..end);
                }
            }
            if let Some(item) = self.items.iter_mut().find(|item| item.id == id)
                && is_here
            {
                item.extents = extents;
            }
        }
        Some(())
    }

    fn read_properties(&mut self, reader: Reader) -> Option<()> {
        let mut list = Reader::new(self.file, reader.clone().find_box(b"ipco")?);
        while let Some((kind, content)) = list.next_box() {
            self.properties.push(Property { kind, content });
            if self.properties.len() > MOST_PROPERTIES {
                return None;
            }
        }
        let mut boxes = reader;
        while let Some((kind, content)) = boxes.next_box() {
            if kind != *b"ipma" {
                continue;
            }
            let mut reader = Reader::new(self.file, content);
            let (version, flags) = reader.version()?;
            for _ in 0..reader.u32()?.min(MOST_ITEMS as u32) {
                let id = reader.number(if version == 0 { 2 } else { 4 })? as u32;
                let count = reader.u8()?;
                let mut numbers = Vec::new();
                for _ in 0..count {
                    // The first bit says whether a reader must know the property.
                    let number = if flags & 1 == 0 {
                        usize::from(reader.u8()? & 0x7f)
                    } else {
                        usize::from(reader.u16()? & 0x7fff)
                    };
                    // They count from 1, and 0 is none.
                    numbers.extend(number.checked_sub(1));
                }
                if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
                    item.properties = numbers;
                }
            }
        }
        Some(())
    }
}

fn items(mut reader: Reader) -> Option<Vec<Item>> {
    let (version, _) = reader.version()?;
    let count = reader.number(if version == 0 { 2 } else { 4 })? as usize;
    if count > MOST_ITEMS {
        return None;
    }
    let mut items = Vec::new();
    while let Some((kind, content)) = reader.next_box() {
        if kind != *b"infe" || items.len() == count {
            continue;
        }
        let mut entry = Reader::new(reader.file, content);
        let (version, _) = entry.version()?;
        // Older versions have no kind.
        if version < 2 {
            continue;
        }
        let id = entry.number(if version == 2 { 2 } else { 4 })? as u32;
        let _protection = entry.u16()?;
        let kind = entry.kind()?;
        let _name = entry.text();
        let is_mime = kind == *b"mime";
        items.push(Item {
            id,
            kind,
            content_type: entry
                .text()
                .filter(|_| is_mime)
                .unwrap_or_default()
                .to_vec(),
            ..Item::default()
        });
    }
    Some(items)
}

fn references(mut reader: Reader) -> Option<Vec<Reference>> {
    let (version, _) = reader.version()?;
    let id_size = if version == 0 { 2 } else { 4 };
    let mut references = Vec::new();
    while let Some((kind, content)) = reader.next_box() {
        let mut entry = Reader::new(reader.file, content);
        let from = entry.number(id_size)? as u32;
        let count = entry.u16()?;
        let to = (0..count).map(|_| Some(entry.number(id_size)? as u32));
        references.push(Reference {
            kind,
            from,
            to: to.collect::<Option<_>>()?,
        });
    }
    Some(references)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HeifPhoto;

    const SAMPLE: &[u8] = include_bytes!("sample.heic");

    #[test]
    fn test_content_decides_what_a_file_is() {
        assert!(is_heif(SAMPLE));
        assert!(!is_heif(b"\0\0\0\x18ftypqt  \0\0\0\0qt  mp42"));
        assert!(!is_heif(b"\xff\xd8\xff"));
        assert!(!is_heif(b""));
        // What follows after the list does not count.
        assert!(!is_heif(b"\0\0\0\x10ftypisom\0\0\0\0heic"));
    }

    #[test]
    fn test_damaged_files_do_not_panic() {
        let read = |file: &[u8]| {
            let Ok(photo) = HeifPhoto::open(file) else {
                return;
            };
            let _ = (photo.size(), photo.orientation(), photo.is_heic());
            let _ = (photo.exif(), photo.xmp(), photo.icc());
            let _ = photo.gain_maps().count();
            let _ = crate::single::single_picture(&photo.container, photo.container.primary());
        };
        for length in 0..SAMPLE.len() {
            read(&SAMPLE[..length]);
        }
        for position in 0..SAMPLE.len() {
            for value in [0, 1, 0x7f, 0xff] {
                let mut file = SAMPLE.to_vec();
                file[position] = value;
                read(&file);
            }
        }
    }
}
