//! トレイに描く Kotoyose のマーク。
//!
//! 左右反転した K と K を背中合わせにし、中央の点で状態を示す。形は Console の
//! `assets/console/js/components/brand-mark.js` (16〜32 px 用の太い版) と同じで、
//! 64 単位の座標をそのまま縮めて描く。点のまわりは透明に抜き、どの背景でも点が線から離れて見える。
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

const HALF_STROKE: f32 = 4.5;
const DOT: f32 = 8.0;
const CUT: f32 = 10.5;
/// 左右反転した K。K はこれを x = 32 で折り返したもの。
const MIRRORED: [((f32, f32), (f32, f32)); 3] = [
    ((24.5, 6.0), (24.5, 58.0)),
    ((24.5, 32.0), (4.5, 9.0)),
    ((24.5, 32.0), (4.5, 55.0)),
];
/// 1 画素あたりの標本数は SAMPLES × SAMPLES。縁を滑らかにする。
const SAMPLES: u32 = 4;

/// `size` 四方の RGBA (行優先、ストレートアルファ) を返す。
pub fn render(size: u32, palette: Palette, dot: Rgba) -> Vec<u8> {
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
                    if let Some(color) = color_at(x, y, palette, dot) {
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

fn color_at(x: f32, y: f32, palette: Palette, dot: Rgba) -> Option<Rgba> {
    let from_center = (x - 32.0).hypot(y - 32.0);
    if from_center <= DOT {
        return Some(dot);
    }
    if from_center <= CUT {
        return None;
    }
    let near = |x: f32| {
        MIRRORED
            .iter()
            .any(|&(a, b)| distance_to_segment((x, y), a, b) <= HALF_STROKE)
    };
    if near(x) {
        Some(palette.mirrored)
    } else if near(64.0 - x) {
        Some(palette.k)
    } else {
        None
    }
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
}
