//! The cartridge map and the 128 by 128 render target.
use crate::atlas::{AtlasFormat, Image};
use crate::player::Vec2;
use crate::runtime::{Content, Frame, HEIGHT, Random, WIDTH, blend};

type Pixel = [u8; 4];
const COLORS: [Pixel; 16] = [
    [0, 0, 0, 255],
    [29, 43, 83, 255],
    [126, 37, 83, 255],
    [0, 135, 81, 255],
    [171, 82, 54, 255],
    [95, 87, 79, 255],
    [194, 195, 199, 255],
    [255, 241, 232, 255],
    [255, 0, 77, 255],
    [255, 163, 0, 255],
    [255, 236, 39, 255],
    [0, 228, 54, 255],
    [41, 173, 255, 255],
    [131, 118, 156, 255],
    [255, 119, 168, 255],
    [255, 204, 170, 255],
];
const FLAGS: [u8; 128] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0,
    3, 3, 3, 3, 3, 3, 3, 3, 4, 4, 4, 2, 2, 0, 0, 0, 3, 3, 3, 3, 3, 3, 3, 3, 4, 4, 4, 2, 2, 2, 2, 2,
    0, 0, 19, 19, 19, 19, 2, 2, 3, 2, 2, 2, 2, 2, 2, 2, 0, 0, 19, 19, 19, 19, 2, 2, 4, 2, 2, 2, 2,
    2, 2, 2, 0, 0, 19, 19, 19, 19, 0, 4, 4, 2, 2, 2, 2, 2, 2, 2, 0, 0, 19, 19, 19, 19, 0, 0, 0, 2,
    2, 2, 2, 2, 2, 2,
];
const FONT: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789~!@#4%^&*()_+-=?:.";

pub(super) fn flag(tile: u8, bit: u8) -> bool {
    FLAGS
        .get(tile as usize)
        .is_some_and(|&f| f & (1 << bit) != 0)
}

pub(super) struct Map(pub Vec<u8>);
impl Map {
    // The installed assembly stores Emulator.MapData as a .NET user string.
    // Identify its length and line layout, independent of executable offsets.
    pub fn decode(exe: &[u8]) -> Option<Self> {
        const BYTES: usize = (8192 * 2 + 95 * 2) * 2;
        let length = ((BYTES + 1) as u32 | 0xc0000000).to_be_bytes();
        for (start, _) in exe
            .windows(4)
            .enumerate()
            .filter(|(_, w)| *w == length.as_slice())
        {
            let bytes = exe.get(start + 4..start + 4 + BYTES)?;
            if bytes
                .chunks_exact(2)
                .any(|p| p[1] != 0 || !(p[0].is_ascii_hexdigit() || matches!(p[0], 10 | 13)))
            {
                continue;
            }
            let text: Vec<_> = bytes.iter().step_by(2).copied().collect();
            let lines = std::str::from_utf8(&text).ok()?.split("\r\n");
            let mut cells = Vec::with_capacity(8192);
            for (row, line) in lines.enumerate() {
                if line.len() != if row < 32 { 256 } else { 128 } {
                    break;
                }
                for x in (0..line.len()).step_by(2) {
                    let tile = u8::from_str_radix(&line[x..x + 2], 16).ok()?;
                    cells.push(if row < 32 { tile } else { tile.rotate_left(4) });
                }
            }
            if cells.len() == 8192 && cells.iter().all(|&tile| tile < 128) {
                return Some(Self(cells));
            }
        }
        None
    }

    pub fn tile(&self, room: usize, x: usize, y: usize) -> u8 {
        self.0[(room / 8 * 16 + y) * 128 + room % 8 * 16 + x]
    }
}

struct Sheet {
    width: usize,
    pixels: Vec<Pixel>,
}

impl Sheet {
    fn pixel(&self, x: usize, y: usize) -> Pixel {
        self.pixels[y * self.width + x]
    }
}

struct Art {
    sprites: Sheet,
    font: Sheet,
    logo: Sheet,
    background: Sheet,
}

impl Art {
    fn load(content: &Content) -> Result<Self, String> {
        let atlas = crate::menu::open_atlas(content, "Gameplay", AtlasFormat::Packed)?;
        let pages = atlas.load_textures().map_err(|e| e.to_string())?;
        let sheet = |name: &str, width: usize, height: usize| -> Result<Sheet, String> {
            let sprite = atlas
                .sprite(name)
                .ok_or_else(|| format!("Missing Gameplay sprite {name}"))?;
            let (dx, dy) = sprite.draw_offset;
            let clip = sprite.clip;
            if (sprite.width as usize, sprite.height as usize) != (width, height)
                || dx < 0
                || dy < 0
                || dx as usize + clip.width as usize > width
                || dy as usize + clip.height as usize > height
            {
                return Err(format!("Unexpected Gameplay sprite bounds for {name}"));
            }
            let Image { rgba, .. } = pages[sprite.source]
                .region(clip)
                .map_err(|e| e.to_string())?;
            let mut pixels = vec![[0; 4]; width * height];
            for (y, row) in rgba
                .as_chunks::<4>()
                .0
                .chunks(clip.width as usize)
                .enumerate()
            {
                let at = (y + dy as usize) * width + dx as usize;
                pixels[at..at + row.len()].copy_from_slice(row);
            }
            Ok(Sheet { width, pixels })
        };
        Ok(Self {
            sprites: sheet("pico8/atlas", 128, 88)?,
            font: sheet("pico8/font", 120, 12)?,
            logo: sheet("pico8/logo", 40, 10)?,
            background: sheet("pico8/consoleBG", WIDTH, HEIGHT)?,
        })
    }
}

pub(super) struct Screen {
    art: Art,
    pixels: Vec<Pixel>,
    pub offset: (i32, i32),
}

impl Screen {
    pub fn load(content: &Content) -> Result<Self, String> {
        Ok(Self {
            art: Art::load(content)?,
            pixels: vec![COLORS[0]; 128 * 128],
            offset: (0, 0),
        })
    }

    pub fn draw(&self, frame: &mut Frame, mirror: bool) {
        frame.clear(COLORS[0]);
        frame.pixels.copy_from_slice(&self.art.background.pixels);
        for y in 0..128 {
            let start = (y + (HEIGHT - 128) / 2) * WIDTH + (WIDTH - 128) / 2;
            let row = &mut frame.pixels[start..start + 128];
            row.copy_from_slice(&self.pixels[y * 128..y * 128 + 128]);
            if mirror {
                row.reverse();
            }
        }
    }

    pub fn clear(&mut self) {
        self.offset = (0, 0);
        self.pixels.fill(COLORS[0]);
    }

    pub fn boot(&mut self, t: i32, rng: &mut Random) {
        match t {
            1 => {
                for y in 0..128 {
                    for x in (2..128).step_by(8) {
                        self.pixels[x + y * 128] = COLORS[rng.below(4) + y / 32];
                    }
                }
            }
            4 => {
                for y in (0..128).step_by(2) {
                    for x in (0..128).step_by(4) {
                        self.pixels[x + y * 128] = COLORS[6 + ((x + y) / 8 & 7)];
                    }
                }
            }
            7 => {
                for y in (0..128).step_by(3) {
                    for x in (2..128).step_by(4) {
                        self.pixels[x + y * 128] = COLORS[10 + rng.below(4)];
                    }
                }
            }
            9 => {
                for row in self.pixels.chunks_mut(128) {
                    for x in (1..127).step_by(2) {
                        row[x] = row[x + 1];
                    }
                }
            }
            12 => {
                for (y, row) in self.pixels.chunks_mut(128).enumerate() {
                    if y % 4 != 0 {
                        row.fill(COLORS[0]);
                    }
                }
            }
            15 => self.clear(),
            30 | 35 | 40 => {
                self.clear();
                for y in 0..10 {
                    for x in 0..40 {
                        blend(
                            &mut self.pixels[(y + 1) * 128 + x + 1],
                            self.art.logo.pixel(x, y),
                        );
                    }
                }
                if t >= 35 {
                    self.print("pico-8 0.1.9B", 1, 18, 6);
                }
                if t >= 40 {
                    self.print("(c) 2014-16 lexaloffle games llp", 1, 24, 6);
                    self.print("booting cartridge..", 1, 36, 6);
                }
            }
            _ => {}
        }
    }

    pub fn swap(&mut self, color: usize) {
        for pixel in &mut self.pixels {
            if [6, 12, 13, 5, 1, 7].iter().any(|&i| *pixel == COLORS[i]) {
                *pixel = COLORS[color];
            }
        }
    }

    pub fn rect(&mut self, x: i32, y: i32, right: i32, bottom: i32, color: usize) {
        let (ox, oy) = self.offset;
        let a = (x.min(right) - ox).clamp(0, 128) as usize;
        let b = (x.max(right) + 1 - ox).clamp(0, 128) as usize;
        for row in (y.min(bottom) - oy).max(0)..=(y.max(bottom) - oy).min(127) {
            let i = row as usize * 128;
            self.pixels[i + a..i + b].fill(COLORS[color]);
        }
    }

    pub fn circle(&mut self, at: Vec2, r: i32, color: usize) {
        let (x, y) = (at.x as i32, at.y as i32);
        self.rect(x - r, y - r + 1, x + r, y + r - 1, color);
        self.rect(x - r + 1, y - r, x + r - 1, y + r, color);
    }

    fn put(&mut self, x: i32, y: i32, color: Pixel) {
        let (x, y) = (x - self.offset.0, y - self.offset.1);
        if (0..128).contains(&x) && (0..128).contains(&y) {
            blend(&mut self.pixels[(y * 128 + x) as usize], color);
        }
    }

    pub fn print(&mut self, text: &str, x: i32, y: i32, color: usize) {
        for (i, c) in text.bytes().enumerate() {
            let Some(index) = FONT.iter().position(|&b| b == c) else {
                continue;
            };
            for dy in 0..6 {
                for dx in 0..4 {
                    if self
                        .art
                        .font
                        .pixel(index % 30 * 4 + dx, index / 30 * 6 + dy)[3]
                        != 0
                    {
                        self.put(x + (i * 4 + dx) as i32, y + dy as i32, COLORS[color]);
                    }
                }
            }
        }
    }

    pub fn sprite(&mut self, id: usize, x: i32, y: i32) {
        self.flipped(id, x, y, false, false);
    }

    pub fn flipped(&mut self, id: usize, x: i32, y: i32, flip_x: bool, flip_y: bool) {
        for dy in 0..8 {
            for dx in 0..8 {
                let sx = id % 16 * 8 + if flip_x { 7 - dx } else { dx };
                let sy = id / 16 * 8 + if flip_y { 7 - dy } else { dy };
                let pixel = self.art.sprites.pixel(sx, sy);
                if pixel[3] != 0 {
                    self.put(x + dx as i32, y + dy as i32, pixel);
                }
            }
        }
    }

    pub fn layer(&mut self, map: &Map, room: usize, bit: u8) {
        let shift = if room == 31 && bit == 1 { 4 } else { 0 };
        for x in 0..16 {
            for y in 0..16 {
                let tile = map.tile(room, x, y);
                if flag(tile, bit) {
                    self.sprite(tile as usize, x as i32 * 8 - shift, y as i32 * 8);
                }
            }
        }
    }
}
