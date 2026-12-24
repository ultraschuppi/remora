//! remora's icon, drawn here rather than kept as a file: a board of four terminals on the
//! app's dark ground, one of them lit in the colour of "needs you". It is the question the
//! app answers, and it still reads at 16 pixels, where a picture of a fish would not.
//!
//! Plain Rust with no dependencies, as the build script compiles this file too, to put the
//! icon into the Windows program (`build.rs`).

/// The ground: the app's backdrop, with a rim one shade lighter so it does not vanish on
/// a dark taskbar.
const GROUND: [u8; 3] = [0x16, 0x16, 0x1a];
const RIM: [u8; 3] = [0x2a, 0x2a, 0x33];
/// A terminal that does not need anyone: a quiet tile.
const QUIET: [u8; 3] = [0x3a, 0x3a, 0x45];
/// The colour of "needs you" on the board (`ui.rs`).
const NEED: [u8; 3] = [0xe8, 0x5d, 0x52];

/// Sizes the Windows program carries; the system picks the nearest.
pub const ICO_SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];

/// The icon at `size` by `size` pixels, as RGBA rows from the top, alpha not premultiplied.
pub fn pixels(size: u32) -> Vec<u8> {
    let s = size as f32;
    let (margin, tile, gap) = layout(size);
    let rim = (0.03 * s).max(1.0);
    let corner = 0.22 * s;
    let inner = s - 2.0 * rim;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            // Coverage of a shape `d` pixels away: its edge spans one pixel. Edges on the
            // pixel grid come out sharp, the round corners smooth.
            let cover = |d: f32| (0.5 - d).clamp(0.0, 1.0);
            let alpha = cover(rounded(px, py, 0.0, 0.0, s, s, corner));
            let mut rgb = RIM.map(f32::from);
            let ground = rounded(px, py, rim, rim, inner, inner, corner - rim);
            over(&mut rgb, GROUND, cover(ground));
            for (col, row) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let tx = margin + col as f32 * (tile + gap);
                let ty = margin + row as f32 * (tile + gap);
                let d = rounded(px, py, tx, ty, tile, tile, 0.05 * s);
                // The lit one sits top right, where it is not simply the first.
                let colour = if (col, row) == (1, 0) { NEED } else { QUIET };
                over(&mut rgb, colour, cover(d));
            }
            out.extend(rgb.map(|c| c.round() as u8));
            out.push((alpha * 255.0).round() as u8);
        }
    }
    out
}

/// Where the tiles go, in whole pixels so that small icons stay sharp: the margin, the
/// side of a tile and the gap between tiles. The gap has the parity of the size, so both
/// margins are equal; at 16 that makes it two pixels, which keeps four tiles from reading
/// as one block.
fn layout(size: u32) -> (f32, f32, f32) {
    let mut gap = ((0.08 * size as f32).round() as u32).max(1);
    if gap % 2 != size % 2 {
        gap = if gap > 1 { gap - 1 } else { gap + 1 };
    }
    let margin = (0.17 * size as f32).round() as u32;
    let tile = (size - 2 * margin - gap) / 2;
    let margin = (size - 2 * tile - gap) / 2;
    (margin as f32, tile as f32, gap as f32)
}

/// Paints `colour` over `rgb` with coverage `a`.
fn over(rgb: &mut [f32; 3], colour: [u8; 3], a: f32) {
    for (c, n) in rgb.iter_mut().zip(colour) {
        *c += (f32::from(n) - *c) * a;
    }
}

/// Signed distance from a point to a rounded rectangle: negative inside.
fn rounded(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let (hw, hh) = (w / 2.0, h / 2.0);
    let qx = (px - (x + hw)).abs() - hw + r;
    let qy = (py - (y + hh)).abs() - hh + r;
    let outside = qx.max(0.0).hypot(qy.max(0.0));
    outside + qx.max(qy).min(0.0) - r
}

/// A Windows `.ico` file holding the icon at each of `sizes` (at most 256), as 32-bit
/// bitmaps: the format every Windows version reads.
pub fn ico(sizes: &[u32]) -> Vec<u8> {
    let mut images = Vec::new();
    for &size in sizes {
        assert!((1..=256).contains(&size), "an .ico holds sizes up to 256");
        let rgba = pixels(size);
        // The mask that bitmaps carry, unused beside the alpha: one bit a pixel, rows
        // padded to four bytes.
        let mask_row = size.div_ceil(32) * 4;
        let mut img = Vec::new();
        for v in [
            40,
            size,
            size * 2,
            1 | (32 << 16),
            0,
            size * size * 4 + mask_row * size,
        ] {
            img.extend(v.to_le_bytes());
        }
        img.extend([0u8; 16]);
        // Rows from the bottom, blue first.
        for row in (0..size).rev() {
            let start = (row * size * 4) as usize;
            for p in rgba[start..start + (size * 4) as usize].chunks(4) {
                img.extend([p[2], p[1], p[0], p[3]]);
            }
        }
        img.resize(img.len() + (mask_row * size) as usize, 0);
        images.push((size, img));
    }
    let mut out = Vec::new();
    out.extend(
        [0u16, 1, images.len() as u16]
            .iter()
            .flat_map(|v| v.to_le_bytes()),
    );
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, img) in &images {
        // 256 is written as 0.
        let side = (*size % 256) as u8;
        out.extend([side, side, 0, 0]);
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        out.extend((img.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for (_, img) in images {
        out.extend(img);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(rgba: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    #[test]
    fn the_lit_tile_is_top_right_and_corners_are_clear() {
        for size in ICO_SIZES {
            let p = pixels(size);
            assert_eq!(p.len(), (size * size * 4) as usize);
            assert_eq!(at(&p, size, 0, 0)[3], 0, "corner clear at {size}");
            let lit = at(&p, size, size * 3 / 4 - 1, size / 4 + 1);
            assert_eq!(&lit[..3], &NEED, "lit tile at {size}");
            let quiet = at(&p, size, size / 4 + 1, size * 3 / 4 - 1);
            assert_eq!(&quiet[..3], &QUIET, "quiet tile at {size}");
            assert_eq!(at(&p, size, size / 2, size / 2)[3], 255);
        }
    }

    #[test]
    fn tiles_sit_on_whole_pixels_with_even_margins() {
        for size in ICO_SIZES {
            let (margin, tile, gap) = layout(size);
            assert!(gap >= 1.0 && tile >= 4.0, "{size}: {tile} {gap}");
            assert_eq!(2.0 * margin + 2.0 * tile + gap, size as f32, "{size}");
        }
        // At 16 the columns between the top tiles are plain ground, so they read as two.
        let p = pixels(16);
        let (margin, tile, gap) = layout(16);
        for x in (margin + tile) as u32..(margin + tile + gap) as u32 {
            assert_eq!(at(&p, 16, x, margin as u32 + 1), [0x16, 0x16, 0x1a, 255]);
        }
    }

    #[test]
    fn ico_lists_each_size_where_its_bitmap_is() {
        let file = ico(&ICO_SIZES);
        assert_eq!(&file[..6], &[0, 0, 1, 0, ICO_SIZES.len() as u8, 0]);
        for (i, size) in ICO_SIZES.iter().enumerate() {
            let entry = &file[6 + 16 * i..6 + 16 * (i + 1)];
            assert_eq!(entry[0] as u32, size % 256);
            let len = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
            let off = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
            assert!(off + len <= file.len());
            // Each bitmap starts with its header: 40 bytes, its width, twice its height.
            let head = &file[off..off + 12];
            assert_eq!(u32::from_le_bytes(head[0..4].try_into().unwrap()), 40);
            assert_eq!(u32::from_le_bytes(head[4..8].try_into().unwrap()), *size);
            assert_eq!(
                u32::from_le_bytes(head[8..12].try_into().unwrap()),
                size * 2
            );
        }
    }
}
