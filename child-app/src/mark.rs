//! Kotoyose のマークを画素で描く。トレイのアイコンと、実行ファイルのアイコン (.ico) に使う。
//!
//! 左右反転した K と K を背中合わせにし、中央の点でつなぐ。形は Console の
//! `assets/console/js/components/brand-mark.js` と同じで、64 単位の座標をそのまま縮めて描く。
//! 16〜32 px には線を太く点を大きくした版 (SMALL)、それより大きい所には通常の版 (REGULAR) を使う。
//! 点のまわりは抜き、どの背景でも点が線から離れて見える。
//! 実行ファイルのアイコンはビルドのたびには描かず、テストが `installer/kotoyose.ico` を描いて照合する。
#![cfg_attr(not(windows), allow(dead_code))]

type Rgba = [u8; 4];

/// 背景の明暗に合わせた 2 つの K の色。
#[derive(Clone, Copy)]
pub struct Palette {
    pub mirrored: Rgba,
    pub k: Rgba,
}

pub const ON_DARK: Palette = Palette {
    mirrored: [0xf5, 0xf7, 0xfa, 255],
    k: [0x1f, 0xe5, 0xc4, 255],
};

pub const ON_LIGHT: Palette = Palette {
    mirrored: [0x1f, 0x26, 0x33, 255],
    k: [0x00, 0xa8, 0x8e, 255],
};

#[cfg(test)]
/// 状態を示さないときの点の色。
pub const BRAND_DOT: Rgba = [0xa9, 0x7b, 0xff, 255];
#[cfg(test)]
/// アプリのアイコンを載せる角丸タイルの色。
const TILE: Rgba = [0x16, 0x1a, 0x24, 255];

type Segment = ((f32, f32), (f32, f32));

/// マークの一つの版。`mirrored` は左右反転した K の線で、K はこれを x = 32 で折り返したもの。
struct Shape {
    half_stroke: f32,
    dot: f32,
    cut: f32,
    mirrored: [Segment; 3],
}

const SMALL: Shape = Shape {
    half_stroke: 4.5,
    dot: 8.0,
    cut: 10.5,
    mirrored: [
        ((24.5, 6.0), (24.5, 58.0)),
        ((24.5, 32.0), (4.5, 9.0)),
        ((24.5, 32.0), (4.5, 55.0)),
    ],
};

#[cfg(test)]
const REGULAR: Shape = Shape {
    half_stroke: 3.5,
    dot: 5.0,
    cut: 6.5,
    mirrored: [
        ((26.5, 10.0), (26.5, 54.0)),
        ((26.5, 32.0), (8.5, 13.0)),
        ((26.5, 32.0), (8.5, 51.0)),
    ],
};

/// 1 画素あたりの標本数は SAMPLES × SAMPLES。縁を滑らかにする。
const SAMPLES: u32 = 4;

/// トレイ用: `size` 四方の RGBA (行優先、ストレートアルファ)。背景は透明。
pub fn render(size: u32, palette: Palette, dot: Rgba) -> Vec<u8> {
    raster(size, |x, y| SMALL.color_at(x, y, palette, dot))
}

#[cfg(test)]
/// 実行ファイルとインストーラーのアイコンの大きさ。
pub const ICON_SIZES: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];

#[cfg(test)]
/// 角丸タイルに載せたマーク。エクスプローラーの明るい背景でも白い K が消えない。
pub fn render_tile(size: u32) -> Vec<u8> {
    let shape = if size >= 48 { &REGULAR } else { &SMALL };
    raster(size, |x, y| {
        if !inside_rounded_square(x, y, 14.0) {
            return None;
        }
        // タイルの内側 72% にマークを置く。
        let (mx, my) = ((x - 9.0) / 0.72, (y - 9.0) / 0.72);
        Some(shape.color_at(mx, my, ON_DARK, BRAND_DOT).unwrap_or(TILE))
    })
}

#[cfg(test)]
/// ICON_SIZES の各大きさのタイルを 32 bit の BMP で収めた .ico。
pub fn app_icon() -> Vec<u8> {
    let images: Vec<(u32, Vec<u8>)> = ICON_SIZES.iter().map(|&size| (size, bmp(size))).collect();
    let mut ico = Vec::new();
    ico.extend(0u16.to_le_bytes());
    ico.extend(1u16.to_le_bytes());
    ico.extend((images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, image) in &images {
        let side = if *size >= 256 { 0 } else { *size as u8 };
        ico.extend([side, side, 0, 0]);
        ico.extend(1u16.to_le_bytes());
        ico.extend(32u16.to_le_bytes());
        ico.extend((image.len() as u32).to_le_bytes());
        ico.extend(offset.to_le_bytes());
        offset += image.len() as u32;
    }
    for (_, image) in images {
        ico.extend(image);
    }
    ico
}

#[cfg(test)]
/// ICO の中の 1 枚: BITMAPINFOHEADER、下の行から並べた BGRA、全面 0 の AND マスク。
fn bmp(size: u32) -> Vec<u8> {
    let pixels = render_tile(size);
    let mask_row = size.div_ceil(32) * 4;
    let mut image = Vec::new();
    image.extend(40u32.to_le_bytes());
    image.extend((size as i32).to_le_bytes());
    image.extend((2 * size as i32).to_le_bytes());
    image.extend(1u16.to_le_bytes());
    image.extend(32u16.to_le_bytes());
    image.extend(0u32.to_le_bytes());
    image.extend((size * size * 4 + mask_row * size).to_le_bytes());
    image.extend([0u8; 16]);
    for row in pixels.chunks((size * 4) as usize).rev() {
        for pixel in row.chunks(4) {
            image.extend([pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    image.extend(std::iter::repeat_n(0u8, (mask_row * size) as usize));
    image
}

fn raster(size: u32, color: impl Fn(f32, f32) -> Option<Rgba>) -> Vec<u8> {
    let scale = 64.0 / size as f32;
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let mut sum = [0.0f32; 3];
            let mut covered = 0u32;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let x = (px as f32 + (sx as f32 + 0.5) / SAMPLES as f32) * scale;
                    let y = (py as f32 + (sy as f32 + 0.5) / SAMPLES as f32) * scale;
                    if let Some(color) = color(x, y) {
                        for (total, channel) in sum.iter_mut().zip(color) {
                            *total += channel as f32;
                        }
                        covered += 1;
                    }
                }
            }
            if covered == 0 {
                pixels.extend([0, 0, 0, 0]);
                continue;
            }
            let alpha = covered as f32 / (SAMPLES * SAMPLES) as f32;
            pixels.extend(sum.map(|total| (total / covered as f32).round() as u8));
            pixels.push((alpha * 255.0).round() as u8);
        }
    }
    pixels
}

impl Shape {
    fn color_at(&self, x: f32, y: f32, palette: Palette, dot: Rgba) -> Option<Rgba> {
        let from_center = (x - 32.0).hypot(y - 32.0);
        if from_center <= self.dot {
            return Some(dot);
        }
        if from_center <= self.cut {
            return None;
        }
        let near = |x: f32| {
            self.mirrored
                .iter()
                .any(|&(a, b)| distance_to_segment((x, y), a, b) <= self.half_stroke)
        };
        if near(x) {
            Some(palette.mirrored)
        } else if near(64.0 - x) {
            Some(palette.k)
        } else {
            None
        }
    }
}

#[cfg(test)]
fn inside_rounded_square(x: f32, y: f32, radius: f32) -> bool {
    if !(0.0..=64.0).contains(&x) || !(0.0..=64.0).contains(&y) {
        return false;
    }
    let cx = x.clamp(radius, 64.0 - radius);
    let cy = y.clamp(radius, 64.0 - radius);
    (x - cx).hypot(y - cy) <= radius
}

fn distance_to_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (p.0 - (a.0 + t * dx)).hypot(p.1 - (a.1 + t * dy))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AMBER: Rgba = [252, 200, 91, 255];

    fn pixel(pixels: &[u8], size: u32, x: u32, y: u32) -> Rgba {
        let at = ((y * size + x) * 4) as usize;
        pixels[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn the_dot_carries_the_state_colour_and_is_cut_out_of_the_strokes() {
        let pixels = render(64, ON_DARK, AMBER);
        assert_eq!(pixel(&pixels, 64, 32, 32), AMBER);
        // Between the dot and the stems: the cut, transparent on any taskbar.
        assert_eq!(pixel(&pixels, 64, 22, 32)[3], 0);
        assert_eq!(
            pixel(&pixels, 64, 41, 31)[3],
            0,
            "the cut runs round the whole dot"
        );
    }

    #[test]
    fn the_mirrored_k_is_left_and_the_k_right() {
        let pixels = render(64, ON_DARK, AMBER);
        assert_eq!(pixel(&pixels, 64, 24, 50), ON_DARK.mirrored);
        assert_eq!(pixel(&pixels, 64, 39, 50), ON_DARK.k);
        assert_eq!(
            pixel(&pixels, 64, 14, 20),
            ON_DARK.mirrored,
            "an arm of the mirrored K"
        );
        assert_eq!(
            pixel(&pixels, 64, 32, 2)[3],
            0,
            "the space between the two stems above the dot"
        );
    }

    #[test]
    fn a_light_taskbar_gets_the_dark_pair_and_every_size_fills_its_square() {
        for size in [16, 20, 24, 32] {
            let pixels = render(size, ON_LIGHT, AMBER);
            assert_eq!(pixels.len(), (size * size * 4) as usize);
            assert_eq!(pixel(&pixels, size, size / 2, size / 2)[..3], AMBER[..3]);
        }
        let pixels = render(64, ON_LIGHT, AMBER);
        assert_eq!(pixel(&pixels, 64, 24, 50), ON_LIGHT.mirrored);
    }

    #[test]
    fn edges_are_smoothed() {
        let pixels = render(16, ON_DARK, AMBER);
        let alphas: Vec<u8> = pixels.chunks(4).map(|p| p[3]).collect();
        assert!(alphas.iter().any(|&a| a > 0 && a < 255));
    }

    #[test]
    fn the_app_icon_is_a_tile_with_the_brand_dot() {
        let pixels = render_tile(64);
        assert_eq!(pixel(&pixels, 64, 32, 32), BRAND_DOT);
        assert_eq!(pixel(&pixels, 64, 32, 4), TILE, "tile behind the mark");
        assert_eq!(pixel(&pixels, 64, 0, 0)[3], 0, "rounded corner");
    }

    #[test]
    fn the_app_icon_holds_every_size() {
        let ico = app_icon();
        assert_eq!(&ico[..6], &[0, 0, 1, 0, ICON_SIZES.len() as u8, 0]);
        for (index, size) in ICON_SIZES.into_iter().enumerate() {
            let entry = &ico[6 + 16 * index..6 + 16 * (index + 1)];
            assert_eq!(entry[0], if size == 256 { 0 } else { size as u8 });
            let bytes = u32::from_le_bytes(entry[8..12].try_into().unwrap());
            let mask = size.div_ceil(32) * 4 * size;
            assert_eq!(bytes, 40 + size * size * 4 + mask);
        }
    }

    /// The installer and the executable use `installer/kotoyose.ico`; it must be what this module draws.
    /// Regenerate with `KOTOYOSE_WRITE_ICON=1 cargo test -p kotoyose-child-app the_committed_icon`.
    #[test]
    fn the_committed_icon_is_current() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/installer/kotoyose.ico");
        if std::env::var_os("KOTOYOSE_WRITE_ICON").is_some() {
            std::fs::write(path, app_icon()).unwrap();
        }
        assert!(
            std::fs::read(path).unwrap() == app_icon(),
            "installer/kotoyose.ico is out of date"
        );
    }
}
