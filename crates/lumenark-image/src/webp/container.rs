//! The RIFF container of a still WebP image, without decoding its pixels.

pub(crate) struct Container {
    pub size: (u32, u32),
    pub icc: Option<Vec<u8>>,
    pub exif: Option<Vec<u8>>,
    pub xmp: Option<Vec<u8>>,
}

pub(crate) fn is_webp(start: &[u8]) -> bool {
    start.len() >= 12 && &start[..4] == b"RIFF" && &start[8..12] == b"WEBP"
}

pub(crate) fn parse(file: &[u8]) -> Result<Container, &'static str> {
    if !is_webp(file) {
        return Err("not a WebP file");
    }
    let declared =
        u32::from_le_bytes(file[4..8].try_into().map_err(|_| "damaged WebP header")?) as usize;
    let end = declared
        .checked_add(8)
        .filter(|end| *end <= file.len() && *end >= 12)
        .ok_or("damaged WebP size")?;
    let mut position = 12;
    let (mut extended, mut lossy, mut lossless) = (None, None, None);
    let (mut icc, mut exif, mut xmp) = (None, None, None);
    while position < end {
        let header = file
            .get(position..position + 8)
            .ok_or("damaged WebP chunk header")?;
        let size = u32::from_le_bytes(
            header[4..8]
                .try_into()
                .map_err(|_| "damaged WebP chunk size")?,
        ) as usize;
        let start = position + 8;
        let stop = start.checked_add(size).ok_or("damaged WebP chunk size")?;
        let data = file.get(start..stop).ok_or("damaged WebP chunk")?;
        match &header[..4] {
            b"VP8X" => extended = Some(extended_size(data)?),
            b"VP8 " => lossy = Some(lossy_size(data)?),
            b"VP8L" => lossless = Some(lossless_size(data)?),
            b"ICCP" if icc.is_none() => icc = Some(data.to_vec()),
            b"EXIF" if exif.is_none() => exif = Some(data.to_vec()),
            b"XMP " if xmp.is_none() => xmp = Some(data.to_vec()),
            b"ANIM" | b"ANMF" => return Err("animated WebP is not supported"),
            _ => {}
        }
        position = stop
            .checked_add(size & 1)
            .filter(|position| *position <= end)
            .ok_or("damaged WebP chunk padding")?;
    }
    if position != end {
        return Err("damaged WebP container size");
    }
    let size = extended
        .or(lossy)
        .or(lossless)
        .ok_or("WebP file contains no still image")?;
    Ok(Container {
        size,
        icc,
        exif,
        xmp,
    })
}

fn extended_size(data: &[u8]) -> Result<(u32, u32), &'static str> {
    if data.len() < 10 {
        return Err("damaged VP8X chunk");
    }
    let number = |start: usize| {
        u32::from(data[start])
            | (u32::from(data[start + 1]) << 8)
            | (u32::from(data[start + 2]) << 16)
    };
    Ok((number(4) + 1, number(7) + 1))
}

fn lossy_size(data: &[u8]) -> Result<(u32, u32), &'static str> {
    if data.len() < 10 || data.get(3..6) != Some(&b"\x9d\x01\x2a"[..]) {
        return Err("damaged VP8 chunk");
    }
    let width = u16::from_le_bytes([data[6], data[7]]) & 0x3fff;
    let height = u16::from_le_bytes([data[8], data[9]]) & 0x3fff;
    Ok((u32::from(width), u32::from(height)))
}

fn lossless_size(data: &[u8]) -> Result<(u32, u32), &'static str> {
    if data.len() < 5 || data[0] != 0x2f {
        return Err("damaged VP8L chunk");
    }
    let bits = u32::from_le_bytes(data[1..5].try_into().map_err(|_| "damaged VP8L header")?);
    if bits >> 29 != 0 {
        return Err("unknown VP8L version");
    }
    Ok(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut result = Vec::new();
        result.extend(kind);
        result.extend((data.len() as u32).to_le_bytes());
        result.extend(data);
        if data.len() % 2 == 1 {
            result.push(0);
        }
        result
    }

    fn file(chunks: &[u8]) -> Vec<u8> {
        let mut result = b"RIFF\0\0\0\0WEBP".to_vec();
        result.extend(chunks);
        let size = (result.len() - 8) as u32;
        result[4..8].copy_from_slice(&size.to_le_bytes());
        result
    }

    fn lossless(width: u32, height: u32) -> Vec<u8> {
        let bits = (width - 1) | ((height - 1) << 14);
        let mut data = vec![0x2f];
        data.extend(bits.to_le_bytes());
        chunk(b"VP8L", &data)
    }

    #[test]
    fn reads_dimensions_and_metadata() {
        let mut chunks = lossless(16, 12);
        chunks.extend(chunk(b"ICCP", b"profile"));
        chunks.extend(chunk(b"EXIF", b"II*\0\x08\0\0\0"));
        chunks.extend(chunk(b"XMP ", b"<x/>"));
        let container = parse(&file(&chunks)).unwrap();
        assert_eq!(container.size, (16, 12));
        assert_eq!(container.icc.as_deref(), Some(&b"profile"[..]));
        assert_eq!(container.exif.as_deref(), Some(&b"II*\0\x08\0\0\0"[..]));
        assert_eq!(container.xmp.as_deref(), Some(&b"<x/>"[..]));
    }

    #[test]
    fn extended_dimensions_have_priority() {
        let mut vp8x = vec![0; 10];
        vp8x[4..7].copy_from_slice(&15_u32.to_le_bytes()[..3]);
        vp8x[7..10].copy_from_slice(&11_u32.to_le_bytes()[..3]);
        let mut chunks = chunk(b"VP8X", &vp8x);
        chunks.extend(lossless(100, 100));
        assert_eq!(parse(&file(&chunks)).unwrap().size, (16, 12));
    }

    #[test]
    fn damaged_and_animated_files_are_rejected() {
        assert!(parse(b"not webp").is_err());
        let mut damaged = file(&lossless(16, 12));
        damaged[4..8].copy_from_slice(&1000_u32.to_le_bytes());
        assert!(parse(&damaged).is_err());
        assert!(parse(&file(&chunk(b"ANIM", &[0; 6]))).is_err());
    }
}
