use image::{ImageDecoder, ImageEncoder};
use std::collections::{HashMap, VecDeque};

pub const IGNORED_SELECTION_HASH: i32 = 0xb84d1a70u32 as i32;
pub const MAX_CURSOR_FILE_BYTES: usize = 2 * 1024 * 1024;
pub const PACKET_CURSOR_VISIBILITY: u8 = 57;

pub fn shape_request(hash: i32) -> Vec<u8> {
    format!("4|||{hash}").into_bytes()
}

pub fn encode_cursor_position(x: i16, y: i16) -> Vec<u8> {
    crate::protocol::encode_byte_array_fields(&[&[28u8], &x.to_le_bytes(), &y.to_le_bytes()])
        .unwrap_or_default()
}

pub fn encode_cursor_visibility(show: bool) -> Vec<u8> {
    crate::protocol::encode_byte_array_fields(&[&[PACKET_CURSOR_VISIBILITY], &[u8::from(show)]])
        .unwrap_or_default()
}

pub fn decode_cursor_visibility(fields: &[Vec<u8>]) -> Option<bool> {
    if fields.len() < 2
        || fields[0].as_slice() != [PACKET_CURSOR_VISIBILITY]
        || fields[1].len() != 1
    {
        return None;
    }
    Some(fields[1][0] != 0)
}

pub fn encode_cursor_selection(hash: i32) -> Vec<u8> {
    crate::protocol::encode_byte_array_fields(&[&[3u8], &hash.to_le_bytes()]).unwrap_or_default()
}

pub fn encode_cursor_shape(hash: i32, cur_bytes: &[u8]) -> Result<Vec<u8>, String> {
    if cur_bytes.is_empty() || cur_bytes.len() > MAX_CURSOR_FILE_BYTES {
        return Err("Cursor file bytes outside valid size range".to_string());
    }
    let compressed = zstd::bulk::compress(cur_bytes, 1)
        .map_err(|e| format!("Zstd cursor compress error: {}", e))?;
    let expected = cur_bytes.len() as i32;
    crate::protocol::encode_byte_array_fields(&[
        &[4u8],
        &hash.to_le_bytes(),
        &expected.to_le_bytes(),
        &compressed,
    ])
}

pub fn compute_cursor_hash(cursor: &RgbaCursor) -> i32 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    };
    mix(&cursor.width.to_le_bytes());
    mix(&cursor.height.to_le_bytes());
    mix(&cursor.hot_x.to_le_bytes());
    mix(&cursor.hot_y.to_le_bytes());
    mix(&(cursor.rgba.len() as u64).to_le_bytes());
    mix(&cursor.rgba);
    let folded = ((h >> 32) ^ h) as i32;
    if folded == IGNORED_SELECTION_HASH {
        folded ^ 1
    } else {
        folded
    }
}

pub fn apply_inverted_outline_rgba(
    r: &mut [u8],
    g: &mut [u8],
    b: &mut [u8],
    a: &mut [u8],
    inverted: &[bool],
    width: usize,
    height: usize,
) {
    let Some(pixel_count) = width.checked_mul(height) else {
        return;
    };
    if r.len() < pixel_count
        || g.len() < pixel_count
        || b.len() < pixel_count
        || a.len() < pixel_count
        || inverted.len() < pixel_count
    {
        return;
    }
    for y in 0..height {
        for x in 0..width {
            let idx = y * width + x;
            if !inverted[idx] {
                continue;
            }
            r[idx] = 255;
            g[idx] = 255;
            b[idx] = 255;
            a[idx] = 255;
            for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx >= 0 && ny >= 0 && (nx as usize) < width && (ny as usize) < height {
                    let n = ny as usize * width + nx as usize;
                    if !inverted[n] && a[n] == 0 {
                        r[n] = 0;
                        g[n] = 0;
                        b[n] = 0;
                        a[n] = 255;
                    }
                }
            }
        }
    }
}

pub fn encode_cur_from_rgba(cursor: &RgbaCursor) -> Result<Vec<u8>, String> {
    if !(1..=256).contains(&cursor.width) || !(1..=256).contains(&cursor.height) {
        return Err("Cursor dimensions must be in 1..=256".to_string());
    }
    let width = cursor.width as usize;
    let height = cursor.height as usize;
    let expected_rgba = width
        .checked_mul(height)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "Cursor pixel buffer overflow".to_string())?;
    if cursor.rgba.len() != expected_rgba {
        return Err("Cursor RGBA buffer length does not match dimensions".to_string());
    }

    let hot_x = cursor.hot_x.min((width - 1) as u16);
    let hot_y = cursor.hot_y.min((height - 1) as u16);
    let px_stride = width * 4;
    let mask_stride = width.div_ceil(32) * 4;
    let px_bytes = px_stride * height;
    let mask_bytes = mask_stride * height;
    let dib_size = 40 + px_bytes + mask_bytes;
    let has_any_alpha = cursor.rgba.as_chunks::<4>().0.iter().any(|px| px[3] != 0);

    let mut out = Vec::with_capacity(22 + dib_size);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.push(if width == 256 { 0 } else { width as u8 });
    out.push(if height == 256 { 0 } else { height as u8 });
    out.push(0);
    out.push(0);
    out.extend_from_slice(&hot_x.to_le_bytes());
    out.extend_from_slice(&hot_y.to_le_bytes());
    out.extend_from_slice(&(dib_size as u32).to_le_bytes());
    out.extend_from_slice(&22u32.to_le_bytes());

    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&((height * 2) as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&((px_bytes + mask_bytes) as u32).to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    for sy in 0..height {
        let y = height - 1 - sy;
        for x in 0..width {
            let src = (y * width + x) * 4;
            let a = cursor.rgba[src + 3];
            if !has_any_alpha {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                out.push(cursor.rgba[src + 2]);
                out.push(cursor.rgba[src + 1]);
                out.push(cursor.rgba[src]);
                out.push(a);
            }
        }
    }

    let mask_offset = out.len();
    out.resize(mask_offset + mask_bytes, 0);
    for sy in 0..height {
        let y = height - 1 - sy;
        let row = &mut out[mask_offset + sy * mask_stride..mask_offset + (sy + 1) * mask_stride];
        for x in 0..width {
            if cursor.rgba[(y * width + x) * 4 + 3] == 0 {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
    }

    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct RgbaCursor {
    pub width: u32,
    pub height: u32,
    pub hot_x: u16,
    pub hot_y: u16,
    pub rgba: Vec<u8>,
}

impl RgbaCursor {
    pub fn to_png(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut out);
        encoder
            .write_image(
                &self.rgba,
                self.width,
                self.height,
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| format!("Failed to encode cursor PNG: {}", e))?;
        Ok(out)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CursorFile {
    pub file_data: Vec<u8>,
    pub resource: Vec<u8>,
    pub image_count: u16,
    pub width: usize,
    pub height: usize,
    pub hot_x: u16,
    pub hot_y: u16,
}

fn word(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

fn long(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

impl CursorFile {
    pub fn decode(data: &[u8]) -> Result<Self, String> {
        if data.len() > MAX_CURSOR_FILE_BYTES {
            return Err("Cursor file exceeds size limit".to_string());
        }
        let b = data;
        if b.len() < 22 || word(b, 0) != 0 || word(b, 2) != 2 {
            return Err("Invalid cursor file header".to_string());
        }
        let count = word(b, 4);
        let dir_end = 6 + count as usize * 16;
        if count == 0 || dir_end > b.len() {
            return Err("Invalid cursor directory entry count".to_string());
        }
        let width = if b[6] == 0 { 256 } else { b[6] as usize };
        let height = if b[7] == 0 { 256 } else { b[7] as usize };
        let (hot_x, hot_y) = (word(b, 10), word(b, 12));
        let size = long(b, 14) as usize;
        let offset = long(b, 18) as usize;
        if b[9] != 0
            || hot_x as usize >= width
            || hot_y as usize >= height
            || size == 0
            || offset < dir_end
            || offset > b.len()
            || size > b.len() - offset
        {
            return Err("Invalid cursor entry bounding parameters".to_string());
        }
        Ok(CursorFile {
            file_data: data.to_vec(),
            resource: b[offset..offset + size].to_vec(),
            image_count: count,
            width,
            height,
            hot_x,
            hot_y,
        })
    }
}

pub fn decode_cur_to_rgba(data: &[u8]) -> Result<RgbaCursor, String> {
    let file = CursorFile::decode(data)?;
    decode_cursor_resource(&file)
}

fn decode_cursor_resource(file: &CursorFile) -> Result<RgbaCursor, String> {
    if !(1..=256).contains(&file.width) || !(1..=256).contains(&file.height) {
        return Err("Invalid cursor dimensions".to_string());
    }

    let mut reader = image::ImageReader::new(std::io::Cursor::new(&file.resource))
        .with_guessed_format()
        .map_err(|e| format!("Failed to inspect cursor image: {}", e))?;

    if reader.format().is_some() {
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(256);
        limits.max_image_height = Some(256);
        limits.max_alloc = Some(4 * 1024 * 1024);
        reader.limits(limits);

        let decoder = reader
            .into_decoder()
            .map_err(|e| format!("Failed to create cursor image decoder: {}", e))?;
        let (dw, dh) = decoder.dimensions();
        if !(1..=256).contains(&dw) || !(1..=256).contains(&dh) {
            return Err("Cursor dimensions in image header outside limits".to_string());
        }

        let img = image::DynamicImage::from_decoder(decoder)
            .map_err(|e| format!("Failed to decode cursor image: {}", e))?;
        let rgba = img.to_rgba8();
        let (w, h) = (rgba.width(), rgba.height());
        if !(1..=256).contains(&w) || !(1..=256).contains(&h) {
            return Err("Decoded cursor dimensions outside limits".to_string());
        }

        return Ok(RgbaCursor {
            width: w,
            height: h,
            hot_x: file.hot_x,
            hot_y: file.hot_y,
            rgba: rgba.into_raw(),
        });
    }

    decode_dib_resource(file)
}

fn decode_dib_resource(file: &CursorFile) -> Result<RgbaCursor, String> {
    let (width, height) = (file.width, file.height);
    let b = &file.resource;
    if b.len() < 12 {
        return Err("Invalid DIB header in cursor resource".to_string());
    }
    let header = long(b, 0) as usize;
    if ![12, 40, 52, 56, 108, 124].contains(&header) || header > b.len() {
        return Err("Unsupported DIB header size".to_string());
    }
    let core = header == 12;
    if !core && (b.len() < 40 || long(b, 16) != 0) {
        return Err("Invalid DIB header in cursor resource".to_string());
    }
    let bits = word(b, if core { 10 } else { 14 }) as usize;
    if ![1, 4, 8, 16, 24, 32].contains(&bits) {
        return Err("Unsupported DIB bits per pixel".to_string());
    }
    let top_down = !core && (long(b, 8) as i32) < 0;
    let declared = if core { 0 } else { long(b, 32) as usize };
    let colors = if bits <= 8 {
        let c = if declared == 0 { 1 << bits } else { declared };
        if c > 1 << bits {
            return Err("Invalid palette color count".to_string());
        }
        c
    } else {
        if declared > 256 {
            return Err("Invalid palette color count".to_string());
        }
        declared
    };

    let pal_stride = if core { 3 } else { 4 };
    let px_off = header + colors * pal_stride;
    let stride = (width * bits).div_ceil(32) * 4;
    let mask_stride = width.div_ceil(32) * 4;
    let mask_off = px_off + stride * height;
    if px_off > b.len() || mask_off > b.len() || mask_stride * height > b.len() - mask_off {
        return Err("DIB cursor data offset overflow".to_string());
    }

    let uses_alpha = bits == 32
        && (0..height).any(|r| (0..width).any(|x| b[px_off + r * stride + x * 4 + 3] != 0));

    let mut r_buf = vec![0u8; width * height];
    let mut g_buf = vec![0u8; width * height];
    let mut b_buf = vec![0u8; width * height];
    let mut a_buf = vec![0u8; width * height];
    let mut inverted = vec![false; width * height];

    for y in 0..height {
        let sy = if top_down { y } else { height - 1 - y };
        let row = px_off + sy * stride;
        let mrow = mask_off + sy * mask_stride;
        for x in 0..width {
            let (bl, g, r, mut a);
            a = 255u8;
            match bits {
                1 | 4 | 8 => {
                    let i = match bits {
                        1 => ((b[row + x / 8] >> (7 - x % 8)) & 1) as usize,
                        4 => ((b[row + x / 2] >> if x % 2 == 0 { 4 } else { 0 }) & 15) as usize,
                        _ => b[row + x] as usize,
                    };
                    if i >= colors {
                        return Err("Palette index out of bounds".to_string());
                    }
                    let e = header + i * pal_stride;
                    (bl, g, r) = (b[e], b[e + 1], b[e + 2]);
                }
                16 => {
                    let v = word(b, row + x * 2);
                    let ex = |c: u16| ((c << 3) | (c >> 2)) as u8;
                    (bl, g, r) = (ex(v & 31), ex((v >> 5) & 31), ex((v >> 10) & 31));
                }
                _ => {
                    let o = row + x * (bits / 8);
                    (bl, g, r) = (b[o], b[o + 1], b[o + 2]);
                    if uses_alpha {
                        a = b[o + 3];
                    }
                }
            }
            if !uses_alpha && b[mrow + x / 8] & (0x80 >> (x % 8)) != 0 {
                if bl != 0 || g != 0 || r != 0 {
                    inverted[y * width + x] = true;
                    continue;
                }
                a = 0;
            }
            let idx = y * width + x;
            r_buf[idx] = r;
            g_buf[idx] = g;
            b_buf[idx] = bl;
            a_buf[idx] = a;
        }
    }

    apply_inverted_outline_rgba(
        &mut r_buf, &mut g_buf, &mut b_buf, &mut a_buf, &inverted, width, height,
    );

    let mut rgba = Vec::with_capacity(width * height * 4);
    for idx in 0..width * height {
        rgba.push(r_buf[idx]);
        rgba.push(g_buf[idx]);
        rgba.push(b_buf[idx]);
        rgba.push(a_buf[idx]);
    }

    Ok(RgbaCursor {
        width: width as u32,
        height: height as u32,
        hot_x: file.hot_x,
        hot_y: file.hot_y,
        rgba,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum CursorCommand {
    Selection(i32),
    Shape { hash: i32, cursor: RgbaCursor },
    Position { x: i16, y: i16 },
}

pub fn decode_cursor_parts(parts: &[Vec<u8>]) -> Result<CursorCommand, String> {
    if parts.is_empty() {
        return Err("Empty cursor parts list".to_string());
    }
    let cmd = *parts[0]
        .first()
        .ok_or_else(|| "Missing command byte".to_string())?;
    match cmd {
        3 => {
            if parts.len() < 2 || parts[1].len() < 4 {
                return Err("Malformed selection command".to_string());
            }
            let hash = i32::from_le_bytes([parts[1][0], parts[1][1], parts[1][2], parts[1][3]]);
            Ok(CursorCommand::Selection(hash))
        }
        4 => {
            if parts.len() < 2 || parts[1].len() < 4 {
                return Err("Malformed shape command".to_string());
            }
            let hash = i32::from_le_bytes([parts[1][0], parts[1][1], parts[1][2], parts[1][3]]);
            let cur_data = if parts.len() >= 4 {
                if parts[2].len() < 4 {
                    return Err("Malformed decompressed size in shape command".to_string());
                }
                let expected =
                    i32::from_le_bytes([parts[2][0], parts[2][1], parts[2][2], parts[2][3]]);
                if expected <= 0 || expected as usize > 16 * 1024 * 1024 {
                    return Err("Invalid decompressed size in shape command".to_string());
                }
                zstd::bulk::decompress(&parts[3], expected as usize)
                    .map_err(|e| format!("Zstd cursor decompress error: {}", e))?
            } else if parts.len() >= 3 {
                parts[2].clone()
            } else {
                return Err("Missing shape payload in cursor parts".to_string());
            };
            let cursor = decode_cur_to_rgba(&cur_data)?;
            Ok(CursorCommand::Shape { hash, cursor })
        }
        28 => {
            if parts.len() < 3 || parts[1].len() < 2 || parts[2].len() < 2 {
                return Err("Malformed position command".to_string());
            }
            let x = i16::from_le_bytes([parts[1][0], parts[1][1]]);
            let y = i16::from_le_bytes([parts[2][0], parts[2][1]]);
            Ok(CursorCommand::Position { x, y })
        }
        _ => Err(format!("Unsupported cursor command: {}", cmd)),
    }
}

pub struct CursorManager {
    cache: HashMap<i32, RgbaCursor>,
    lru_order: VecDeque<i32>,
    max_entries: usize,
    max_memory_bytes: usize,
    current_memory_bytes: usize,
    requested_hashes: VecDeque<i32>,
    active_hash: Option<i32>,
    position: Option<(i16, i16)>,
}

impl Default for CursorManager {
    fn default() -> Self {
        Self::new(64, 16 * 1024 * 1024)
    }
}

impl CursorManager {
    pub fn new(max_entries: usize, max_memory_bytes: usize) -> Self {
        Self {
            cache: HashMap::new(),
            lru_order: VecDeque::new(),
            max_entries,
            max_memory_bytes,
            current_memory_bytes: 0,
            requested_hashes: VecDeque::new(),
            active_hash: None,
            position: None,
        }
    }

    pub fn handle_command(&mut self, cmd: CursorCommand) -> Option<Vec<u8>> {
        match cmd {
            CursorCommand::Selection(hash) => {
                if hash == IGNORED_SELECTION_HASH {
                    return None;
                }
                self.active_hash = Some(hash);
                if self.cache.contains_key(&hash) {
                    self.touch(hash);
                    return None;
                }
                if self.requested_hashes.contains(&hash) {
                    return None;
                }
                while self.requested_hashes.len() >= self.max_entries {
                    self.requested_hashes.pop_front();
                }
                self.requested_hashes.push_back(hash);
                Some(shape_request(hash))
            }
            CursorCommand::Shape { hash, cursor } => {
                self.requested_hashes.retain(|&h| h != hash);
                let cursor_bytes = cursor.rgba.len();
                if cursor_bytes > self.max_memory_bytes {
                    return None;
                }

                if let Some(old) = self.cache.remove(&hash) {
                    self.current_memory_bytes =
                        self.current_memory_bytes.saturating_sub(old.rgba.len());
                }
                self.lru_order.retain(|&h| h != hash);

                while !self.lru_order.is_empty()
                    && (self.cache.len() >= self.max_entries
                        || self.current_memory_bytes + cursor_bytes > self.max_memory_bytes)
                {
                    if let Some(oldest) = self.lru_order.pop_front() {
                        if let Some(evicted) = self.cache.remove(&oldest) {
                            self.current_memory_bytes =
                                self.current_memory_bytes.saturating_sub(evicted.rgba.len());
                        }
                    }
                }

                self.current_memory_bytes += cursor_bytes;
                self.cache.insert(hash, cursor);
                self.lru_order.push_back(hash);
                None
            }
            CursorCommand::Position { x, y } => {
                self.position = Some((x, y));
                None
            }
        }
    }

    fn touch(&mut self, hash: i32) {
        self.lru_order.retain(|&h| h != hash);
        self.lru_order.push_back(hash);
    }

    pub fn current_cursor(&self) -> Option<&RgbaCursor> {
        self.active_hash.and_then(|h| self.cache.get(&h))
    }

    pub fn position(&self) -> (i16, i16) {
        self.position.unwrap_or((0, 0))
    }

    pub fn has_position(&self) -> bool {
        self.position.is_some()
    }

    pub fn active_hash(&self) -> Option<i32> {
        self.active_hash
    }

    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    pub fn memory_usage(&self) -> usize {
        self.current_memory_bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_test_cur_file(
        width: u8,
        height: u8,
        hot_x: u16,
        hot_y: u16,
        png_data: &[u8],
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());

        out.push(width);
        out.push(height);
        out.push(0);
        out.push(0);
        out.extend_from_slice(&hot_x.to_le_bytes());
        out.extend_from_slice(&hot_y.to_le_bytes());
        out.extend_from_slice(&(png_data.len() as u32).to_le_bytes());
        out.extend_from_slice(&22u32.to_le_bytes());

        out.extend_from_slice(png_data);
        out
    }

    #[test]
    fn test_shape_request_format() {
        assert_eq!(shape_request(12345), b"4|||12345");
        assert_eq!(shape_request(-9876), b"4|||-9876");
    }

    #[test]
    fn test_png_cursor_decode_and_png_roundtrip() {
        let cursor_orig = RgbaCursor {
            width: 2,
            height: 2,
            hot_x: 0,
            hot_y: 1,
            rgba: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
            ],
        };
        let png_bytes = cursor_orig.to_png().unwrap();
        let cur_file = build_test_cur_file(2, 2, 0, 1, &png_bytes);

        let decoded = decode_cur_to_rgba(&cur_file).unwrap();
        assert_eq!(decoded.width, 2);
        assert_eq!(decoded.height, 2);
        assert_eq!(decoded.hot_x, 0);
        assert_eq!(decoded.hot_y, 1);
        assert_eq!(decoded.rgba, cursor_orig.rgba);
    }

    #[test]
    fn test_decode_cursor_parts_commands() {
        let parts3 = vec![vec![3u8], 42i32.to_le_bytes().to_vec()];
        let cmd3 = decode_cursor_parts(&parts3).unwrap();
        assert_eq!(cmd3, CursorCommand::Selection(42));

        let parts28 = vec![
            vec![28u8],
            150i16.to_le_bytes().to_vec(),
            250i16.to_le_bytes().to_vec(),
        ];
        let cmd28 = decode_cursor_parts(&parts28).unwrap();
        assert_eq!(cmd28, CursorCommand::Position { x: 150, y: 250 });

        let cursor_orig = RgbaCursor {
            width: 2,
            height: 2,
            hot_x: 0,
            hot_y: 0,
            rgba: vec![255; 16],
        };
        let png_bytes = cursor_orig.to_png().unwrap();
        let cur_file = build_test_cur_file(2, 2, 0, 0, &png_bytes);
        let compressed = zstd::bulk::compress(&cur_file, 1).unwrap();
        let parts4 = vec![
            vec![4u8],
            99i32.to_le_bytes().to_vec(),
            (cur_file.len() as i32).to_le_bytes().to_vec(),
            compressed,
        ];
        let cmd4 = decode_cursor_parts(&parts4).unwrap();
        match cmd4 {
            CursorCommand::Shape { hash, cursor } => {
                assert_eq!(hash, 99);
                assert_eq!(cursor.width, 2);
                assert_eq!(cursor.height, 2);
            }
            _ => panic!("Expected shape command"),
        }
    }

    #[test]
    fn test_cursor_manager_lru_and_deduplication() {
        let mut mgr = CursorManager::new(2, 1024);

        let req1 = mgr.handle_command(CursorCommand::Selection(101));
        assert_eq!(req1, Some(shape_request(101)));
        assert_eq!(mgr.active_hash(), Some(101));

        let req1_dup = mgr.handle_command(CursorCommand::Selection(101));
        assert_eq!(req1_dup, None);

        let req_ignored = mgr.handle_command(CursorCommand::Selection(IGNORED_SELECTION_HASH));
        assert_eq!(req_ignored, None);

        let cursor1 = RgbaCursor {
            width: 2,
            height: 2,
            hot_x: 0,
            hot_y: 0,
            rgba: vec![200; 16],
        };
        mgr.handle_command(CursorCommand::Shape {
            hash: 101,
            cursor: cursor1.clone(),
        });
        assert_eq!(mgr.cache_len(), 1);
        assert_eq!(mgr.current_cursor().unwrap().rgba, cursor1.rgba);

        let req1_hit = mgr.handle_command(CursorCommand::Selection(101));
        assert_eq!(req1_hit, None);

        mgr.handle_command(CursorCommand::Position { x: 50, y: 75 });
        assert_eq!(mgr.position(), (50, 75));
    }

    #[test]
    fn test_decode_cursor_oversized_png_rejected_before_alloc() {
        let oversized = RgbaCursor {
            width: 300,
            height: 300,
            hot_x: 0,
            hot_y: 0,
            rgba: vec![0u8; 300 * 300 * 4],
        };
        let png_bytes = oversized.to_png().unwrap();
        let cur_file = CursorFile {
            file_data: Vec::new(),
            resource: png_bytes,
            image_count: 1,
            width: 256,
            height: 256,
            hot_x: 0,
            hot_y: 0,
        };
        assert!(decode_cursor_resource(&cur_file).is_err());
    }

    #[test]
    fn test_cursor_manager_rejects_oversized_cursor_exceeding_max_memory() {
        let mut mgr = CursorManager::new(4, 100);
        let big_cursor = RgbaCursor {
            width: 10,
            height: 10,
            hot_x: 0,
            hot_y: 0,
            rgba: vec![0u8; 400],
        };
        mgr.handle_command(CursorCommand::Shape {
            hash: 55,
            cursor: big_cursor,
        });
        assert_eq!(mgr.cache_len(), 0);
        assert_eq!(mgr.memory_usage(), 0);
    }

    #[test]
    fn test_encode_cursor_position_roundtrip_and_has_position() {
        for (x, y) in [(0, 0), (150, 250), (-320, -48), (i16::MAX, i16::MIN)] {
            let wire = encode_cursor_position(x, y);
            let parts = crate::protocol::decode_byte_array_fields(&wire).unwrap();
            let cmd = decode_cursor_parts(&parts).unwrap();
            assert_eq!(cmd, CursorCommand::Position { x, y });
        }

        let mut mgr = CursorManager::default();
        assert!(!mgr.has_position());
        assert_eq!(mgr.position(), (0, 0));

        mgr.handle_command(CursorCommand::Position { x: -45, y: 120 });
        assert!(mgr.has_position());
        assert_eq!(mgr.position(), (-45, 120));
    }

    #[test]
    fn test_encode_cur_from_rgba_roundtrip_alpha_and_all_transparent() {
        let semi = RgbaCursor {
            width: 3,
            height: 2,
            hot_x: 1,
            hot_y: 1,
            rgba: vec![
                255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 0, 0, 10, 20, 30, 64, 0, 0, 255, 255, 42, 99,
                17, 0,
            ],
        };
        let cur_bytes = encode_cur_from_rgba(&semi).unwrap();
        let decoded = decode_cur_to_rgba(&cur_bytes).unwrap();
        assert_eq!(decoded, semi);

        let all_transparent = RgbaCursor {
            width: 4,
            height: 4,
            hot_x: 9,
            hot_y: 7,
            rgba: vec![0u8; 4 * 4 * 4],
        };
        let cur_trans = encode_cur_from_rgba(&all_transparent).unwrap();
        let decoded_trans = decode_cur_to_rgba(&cur_trans).unwrap();
        assert_eq!(decoded_trans.width, 4);
        assert_eq!(decoded_trans.height, 4);
        assert_eq!(decoded_trans.hot_x, 3);
        assert_eq!(decoded_trans.hot_y, 3);
        assert_eq!(decoded_trans.rgba, all_transparent.rgba);

        let bad_dims = RgbaCursor {
            width: 0,
            height: 2,
            hot_x: 0,
            hot_y: 0,
            rgba: Vec::new(),
        };
        assert!(encode_cur_from_rgba(&bad_dims).is_err());

        let max_cursor = RgbaCursor {
            width: 256,
            height: 256,
            hot_x: 255,
            hot_y: 255,
            rgba: vec![0u8; 256 * 256 * 4],
        };
        let max_cur = encode_cur_from_rgba(&max_cursor).unwrap();
        assert_eq!(decode_cur_to_rgba(&max_cur).unwrap(), max_cursor);
    }

    #[test]
    fn test_encode_cursor_selection_shape_and_hash_roundtrip() {
        let cursor = RgbaCursor {
            width: 2,
            height: 2,
            hot_x: 1,
            hot_y: 0,
            rgba: vec![
                255, 255, 255, 255, 0, 0, 0, 0, 12, 34, 56, 180, 0, 0, 0, 255,
            ],
        };
        let hash = compute_cursor_hash(&cursor);
        assert_ne!(hash, IGNORED_SELECTION_HASH);
        assert_eq!(hash, compute_cursor_hash(&cursor));

        let mut changed_hot = cursor.clone();
        changed_hot.hot_x = 0;
        assert_ne!(compute_cursor_hash(&changed_hot), hash);

        let cur_bytes = encode_cur_from_rgba(&cursor).unwrap();
        let sel_wire = encode_cursor_selection(hash);
        let shape_wire = encode_cursor_shape(hash, &cur_bytes).unwrap();

        let sel_parts = crate::protocol::decode_byte_array_fields(&sel_wire).unwrap();
        assert_eq!(
            decode_cursor_parts(&sel_parts).unwrap(),
            CursorCommand::Selection(hash)
        );

        let shape_parts = crate::protocol::decode_byte_array_fields(&shape_wire).unwrap();
        let shape_cmd = decode_cursor_parts(&shape_parts).unwrap();
        assert_eq!(
            shape_cmd,
            CursorCommand::Shape {
                hash,
                cursor: cursor.clone()
            }
        );

        let mut mgr = CursorManager::default();
        assert_eq!(
            mgr.handle_command(decode_cursor_parts(&sel_parts).unwrap()),
            Some(shape_request(hash))
        );
        assert_eq!(mgr.handle_command(shape_cmd), None);
        assert_eq!(mgr.current_cursor(), Some(&cursor));
    }

    #[test]
    fn test_cursor_visibility_packet_roundtrip() {
        for show in [true, false] {
            let wire = encode_cursor_visibility(show);
            let fields = crate::protocol::decode_byte_array_fields(&wire).unwrap();
            assert_eq!(decode_cursor_visibility(&fields), Some(show));
        }
        assert_eq!(
            decode_cursor_visibility(&[vec![PACKET_CURSOR_VISIBILITY]]),
            None
        );
        assert_eq!(
            decode_cursor_visibility(&[vec![PACKET_CURSOR_VISIBILITY], vec![]]),
            None
        );
        assert_eq!(
            decode_cursor_visibility(&[vec![PACKET_CURSOR_VISIBILITY], vec![1, 2]]),
            None
        );
        assert_eq!(decode_cursor_visibility(&[vec![56u8], vec![1u8]]), None);
    }
}
