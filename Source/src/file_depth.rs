use std::path::Path;

use crate::catalog::Kind;

pub fn read(
    kind: Kind,
    path: &Path,
    len: u64,
    read_at: impl FnMut(u64, &mut [u8]) -> bool,
) -> Option<u8> {
    let mut input = Header {
        len,
        reads: 512,
        read_at,
    };
    if kind == Kind::Jpeg {
        return jpeg(&mut input, 0);
    }
    let extension = path.extension()?.as_encoded_bytes().to_ascii_lowercase();
    match extension.as_slice() {
        b"cr3" => cr3(&mut input),
        b"raf" if &input.at::<16>(0)? == b"FUJIFILMCCD-RAW " => {
            let offset = be32(input.at(100)?);
            tiff(&mut input, offset, false, true)
        }
        _ => tiff(&mut input, 0, extension == b"cr2", false),
    }
}

struct Header<R> {
    len: u64,
    reads: usize,
    read_at: R,
}

impl<R: FnMut(u64, &mut [u8]) -> bool> Header<R> {
    fn fill(&mut self, offset: u64, bytes: &mut [u8]) -> Option<()> {
        if offset.checked_add(bytes.len() as u64)? > self.len {
            return None;
        }
        self.reads = self.reads.checked_sub(1)?;
        (self.read_at)(offset, bytes).then_some(())
    }

    fn at<const N: usize>(&mut self, offset: u64) -> Option<[u8; N]> {
        let mut bytes = [0; N];
        self.fill(offset, &mut bytes)?;
        Some(bytes)
    }
}

fn be32(bytes: [u8; 4]) -> u64 {
    u32::from_be_bytes(bytes).into()
}

fn depth(value: u64) -> Option<u8> {
    (1..=32).contains(&value).then_some(value as u8)
}

// The sample precision is in the JPEG start-of-frame marker, outside EXIF.
fn jpeg(input: &mut Header<impl FnMut(u64, &mut [u8]) -> bool>, start: u64) -> Option<u8> {
    if input.at::<2>(start)? != [0xff, 0xd8] {
        return None;
    }
    let mut offset = start + 2;
    while offset < input.len {
        let [prefix, marker] = input.at(offset)?;
        if prefix != 0xff || matches!(marker, 0 | 0xd8 | 0xd9 | 0xda) {
            return None;
        }
        if marker == 0xff {
            offset += 1;
            continue;
        }
        let size = u64::from(u16::from_be_bytes(input.at(offset + 2)?));
        let end = offset.checked_add(2 + size)?;
        if size < 2 || end > input.len {
            return None;
        }
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            let frame = input.at::<6>(offset + 4)?;
            let components = u64::from(frame[5]);
            return (components > 0 && size >= 8 + 3 * components)
                .then(|| depth(u64::from(frame[0])))
                .flatten();
        }
        offset = end;
    }
    None
}

fn tiff(
    input: &mut Header<impl FnMut(u64, &mut [u8]) -> bool>,
    base: u64,
    canon: bool,
    fuji: bool,
) -> Option<u8> {
    let header = input.at::<8>(base)?;
    let little = match &header[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let short = |bytes: &[u8]| {
        let bytes = bytes[..2].try_into().unwrap();
        u64::from(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let long = |bytes: &[u8]| {
        let bytes = bytes[..4].try_into().unwrap();
        u64::from(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    };
    let magic = short(&header[2..]);
    if !matches!(magic, 42 | 0x55 | 0x4f52 | 0x5352) {
        return None;
    }
    let is_cr2 = canon && input.at::<2>(base + 8) == Some(*b"CR");
    let raw_ifd = if is_cr2 {
        long(&input.at::<4>(base + 12)?)
    } else {
        0
    };
    let mut pending = vec![long(&header[4..]), raw_ifd];
    let mut seen = Vec::new();
    let mut best = None::<(u64, u8)>;
    while let Some(relative) = pending.pop() {
        if relative == 0 || seen.contains(&relative) {
            continue;
        }
        if seen.len() == 16 {
            break;
        }
        seen.push(relative);
        let offset = base + relative;
        let Some(count) = input.at::<2>(offset).map(|n| short(&n) as usize) else {
            continue;
        };
        if count > 512 {
            continue;
        }
        let mut entries = vec![0; count * 12 + 4];
        if input.fill(offset + 2, &mut entries).is_none() {
            continue;
        }
        pending.push(long(&entries[count * 12..]));
        let mut width = 0;
        let mut height = 0;
        let mut photo = 0;
        let mut reduced = false;
        let mut bits = None;
        let mut raw_bits = None;
        let mut strip = None;
        for entry in entries[..count * 12].as_chunks::<12>().0 {
            let tag = short(entry);
            let format = short(&entry[2..]);
            let count = long(&entry[4..]);
            let value = &entry[8..];
            let scalar = match (format, count) {
                (3, 1) => Some(short(value)),
                (4 | 13, 1) => Some(long(value)),
                _ => None,
            };
            match tag {
                254 => reduced = scalar.unwrap_or(0) & 1 != 0,
                256 => width = scalar.unwrap_or(0),
                257 => height = scalar.unwrap_or(0),
                258 if format == 3 && (1..=8).contains(&count) => {
                    let mut samples = [0; 16];
                    let length = 2 * count as usize;
                    if length <= value.len() {
                        samples[..length].copy_from_slice(&value[..length]);
                    } else if input
                        .fill(base + long(value), &mut samples[..length])
                        .is_none()
                    {
                        continue;
                    }
                    let first = short(&samples);
                    if samples[..length]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .all(|sample| short(sample) == first)
                    {
                        bits = depth(first);
                    }
                }
                262 => photo = scalar.unwrap_or(0),
                273 if is_cr2 => strip = scalar,
                0x000a if magic == 0x55 && seen.len() == 1 => raw_bits = scalar.and_then(depth),
                0xf003 if fuji => raw_bits = scalar.and_then(depth),
                330 | 0xf000 if (tag == 330 || fuji) && matches!(format, 4 | 13) => {
                    if count == 1 {
                        pending.push(long(value));
                    } else if (2..=16).contains(&count) {
                        let mut offsets = [0; 64];
                        let length = 4 * count as usize;
                        if input
                            .fill(base + long(value), &mut offsets[..length])
                            .is_some()
                        {
                            pending.extend(
                                offsets[..length]
                                    .as_chunks::<4>()
                                    .0
                                    .iter()
                                    .map(|offset| long(offset)),
                            );
                        }
                    }
                }
                _ => (),
            }
        }
        if !reduced && (raw_bits.is_some() || relative == raw_ifd || matches!(photo, 32803 | 34892))
        {
            if relative == raw_ifd
                && let Some(offset) = strip
                && let Some(precision) = jpeg(input, base + offset)
            {
                bits = Some(precision);
            }
            if let Some(precision) = raw_bits.or(bits) {
                let area = width * height;
                if best.is_none_or(|(previous, _)| area > previous) {
                    best = Some((area, precision));
                }
            }
        }
    }
    best.map(|(_, bits)| bits)
}

fn cr3(input: &mut Header<impl FnMut(u64, &mut [u8]) -> bool>) -> Option<u8> {
    let mut best = None::<(u64, u8)>;
    // Only follow the Canon RAW sample-entry path. Skip pixel data and previews.
    let path = [
        (*b"moov", 0),
        (*b"trak", 0),
        (*b"mdia", 0),
        (*b"minf", 0),
        (*b"stbl", 0),
        (*b"stsd", 8),
        (*b"CRAW", 82),
        (*b"CMP1", 0),
    ];
    let mut todo = vec![(0, input.len, 0)];
    while let Some((mut start, end, level)) = todo.pop() {
        while end.saturating_sub(start) >= 8 {
            let Some(header) = input.at::<8>(start) else {
                break;
            };
            let mut size = be32(header[..4].try_into().unwrap());
            let mut header_size = 8;
            if size == 1 {
                size = u64::from_be_bytes(input.at(start + 8)?);
                header_size = 16;
            } else if size == 0 {
                size = end - start;
            }
            let stop = start.checked_add(size)?;
            if size < header_size || stop > end {
                break;
            }
            let (code, skip) = path[level];
            if header[4..] == code {
                let payload = start + header_size;
                if level + 1 < path.len() {
                    if todo.len() < 64 && stop - payload >= skip {
                        todo.push((payload + skip, stop, level + 1));
                    }
                } else if stop - payload >= 40
                    && let Some(info) = input.at::<40>(payload)
                    && matches!(&info[4..6], [1 | 2, 0])
                    && info[25] >> 4 == 4
                {
                    let w = be32(info[8..12].try_into().unwrap());
                    let h = be32(info[12..16].try_into().unwrap());
                    let extra = info[32] & 0x80 != 0 && stop - payload >= 85;
                    let bits = if extra {
                        let tail = input.at::<29>(payload + 56)?;
                        if tail[0] & 0x40 != 0 {
                            tail[28]
                        } else {
                            info[24]
                        }
                    } else {
                        info[24]
                    };
                    if (9..=16).contains(&bits)
                        && w > 0
                        && h > 0
                        && best.is_none_or(|(area, _)| w * h > area)
                    {
                        best = Some((w * h, bits));
                    }
                }
            }
            start = stop;
        }
    }
    best.map(|(_, bits)| bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(kind: Kind, name: &str, bytes: &[u8]) -> Option<u8> {
        read(kind, Path::new(name), bytes.len() as u64, |offset, out| {
            out.copy_from_slice(&bytes[offset as usize..][..out.len()]);
            true
        })
    }

    fn ifd(tags: &[(u16, u16, u32)], next: u32) -> Vec<u8> {
        let mut result = (tags.len() as u16).to_le_bytes().to_vec();
        for (tag, format, value) in tags {
            result.extend(tag.to_le_bytes());
            result.extend(format.to_le_bytes());
            result.extend(1u32.to_le_bytes());
            result.extend(value.to_le_bytes());
        }
        result.extend(next.to_le_bytes());
        result
    }

    #[test]
    fn jpeg_uses_frame_precision_instead_of_exif() {
        let bytes = crate::preview::tests::jpeg_fixture();
        assert_eq!(probe(Kind::Jpeg, "camera.jpg", &bytes), Some(8));
        assert_eq!(probe(Kind::Jpeg, "camera.jpg", &bytes[..12]), None);
        let sof = [0xff, 0xd8, 0xff, 0xc3, 0, 11, 12, 0, 1, 0, 1, 1, 1, 0x11, 0];
        assert_eq!(probe(Kind::Jpeg, "camera.jpg", &sof), Some(12));
    }

    #[test]
    fn raw_uses_cfa_subifd_and_ignores_preview_bits() {
        let mut bytes = b"II*\0\x08\0\0\0".to_vec();
        bytes.extend(ifd(&[(258, 3, 8), (262, 3, 2)], 0));
        assert_eq!(probe(Kind::Raw, "camera.NEF", &bytes), None);
        let mut bytes = b"II*\0\x08\0\0\0".to_vec();
        bytes.extend(ifd(&[(258, 3, 8), (262, 3, 2), (330, 4, 50)], 0));
        assert_eq!(bytes.len(), 50);
        bytes.extend(ifd(&[(258, 3, 14), (262, 3, 32803)], 0));
        assert_eq!(probe(Kind::Raw, "camera.NEF", &bytes), Some(14));
    }

    #[test]
    fn reads_panasonic_and_fuji_sensor_depth() {
        let mut rw2 = b"IIU\0\x08\0\0\0".to_vec();
        rw2.extend(ifd(&[(0x000a, 3, 12)], 0));
        assert_eq!(probe(Kind::Raw, "camera.RW2", &rw2), Some(12));

        let mut raf = vec![0; 108];
        raf[..16].copy_from_slice(b"FUJIFILMCCD-RAW ");
        raf[100..104].copy_from_slice(&108u32.to_be_bytes());
        raf.extend(b"II*\0\x08\0\0\0");
        raf.extend(ifd(&[(0xf003, 3, 14)], 0));
        assert_eq!(probe(Kind::Raw, "camera.RAF", &raf), Some(14));
    }

    #[test]
    fn canon_cr2_uses_the_raw_jpeg_precision() {
        let mut bytes = b"II*\0\x10\0\0\0CR\x02\0\x10\0\0\0".to_vec();
        bytes.extend(ifd(&[(258, 3, 16), (273, 4, 46)], 0));
        assert_eq!(bytes.len(), 46);
        bytes.extend([0xff, 0xd8, 0xff, 0xc3, 0, 11, 14, 0, 1, 0, 1, 1, 1, 0x11, 0]);
        assert_eq!(probe(Kind::Raw, "camera.CR2", &bytes), Some(14));
    }

    #[test]
    fn cr3_reads_raw_track_depth() {
        fn atom(name: &[u8; 4], padding: usize, payload: &[u8]) -> Vec<u8> {
            let mut result = ((8 + padding + payload.len()) as u32)
                .to_be_bytes()
                .to_vec();
            result.extend(name);
            result.resize(8 + padding, 0);
            result.extend(payload);
            result
        }
        let mut info = [0; 40];
        info[4] = 1;
        info[8..12].copy_from_slice(&6000u32.to_be_bytes());
        info[12..16].copy_from_slice(&4000u32.to_be_bytes());
        info[24] = 14;
        info[25] = 0x40;
        let mut bytes = atom(b"CMP1", 0, &info);
        for (name, padding) in [
            (b"CRAW", 82),
            (b"stsd", 8),
            (b"stbl", 0),
            (b"minf", 0),
            (b"mdia", 0),
            (b"trak", 0),
            (b"moov", 0),
        ] {
            bytes = atom(name, padding, &bytes);
        }
        assert_eq!(probe(Kind::Raw, "camera.CR3", &bytes), Some(14));
        assert_eq!(
            probe(Kind::Raw, "camera.CR3", &bytes[..bytes.len() - 1]),
            None
        );
    }
}
