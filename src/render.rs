//! Drawing into the window's pixel buffer, on the processor.
//!
//! A note is small enough that a full repaint takes well under a millisecond, and drawing on
//! the processor avoids the start-up cost of setting up the graphics card.

use cosmic_text::Color;

pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub width: u32,
    pub height: u32,
}

/// A rectangle that drawing is limited to.
#[derive(Clone, Copy)]
pub struct Clip {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

impl Canvas<'_> {
    pub fn full(&self) -> Clip {
        Clip {
            x0: 0,
            y0: 0,
            x1: self.width as i32,
            y1: self.height as i32,
        }
    }

    pub fn fill(&mut self, color: u32) {
        self.pixels.fill(color);
    }

    /// Paints `color` over the rectangle, blending by its alpha, within `clip`.
    pub fn blend_rect(&mut self, x: i32, y: i32, w: u32, h: u32, color: Color, clip: Clip) {
        let alpha = color.a() as u32;
        if alpha == 0 {
            return;
        }
        let x0 = x.max(clip.x0).max(0);
        let y0 = y.max(clip.y0).max(0);
        let x1 = (x + w as i32).min(clip.x1).min(self.width as i32);
        let y1 = (y + h as i32).min(clip.y1).min(self.height as i32);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let src = rgb(color.r(), color.g(), color.b());
        let stride = self.width as usize;
        for row in y0..y1 {
            let line = &mut self.pixels[row as usize * stride..][x0 as usize..x1 as usize];
            if alpha == 255 {
                line.fill(src);
            } else {
                for px in line {
                    *px = blend(*px, src, alpha);
                }
            }
        }
    }
}

#[inline]
fn blend(dst: u32, src: u32, alpha: u32) -> u32 {
    let inv = 255 - alpha;
    let channel = |shift: u32| {
        let d = (dst >> shift) & 0xff;
        let s = (src >> shift) & 0xff;
        ((s * alpha + d * inv + 127) / 255) << shift
    };
    channel(16) | channel(8) | channel(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_and_half_transparent_rectangles() {
        let mut pixels = vec![rgb(255, 255, 255); 4 * 4];
        let mut canvas = Canvas {
            pixels: &mut pixels,
            width: 4,
            height: 4,
        };
        let clip = canvas.full();
        canvas.blend_rect(0, 0, 2, 2, Color::rgba(0, 0, 0, 255), clip);
        canvas.blend_rect(2, 2, 9, 9, Color::rgba(0, 0, 0, 128), clip);
        assert_eq!(pixels[0], rgb(0, 0, 0));
        assert_eq!(pixels[2 * 4 + 2], rgb(127, 127, 127));
        assert_eq!(pixels[3], rgb(255, 255, 255));
    }

    #[test]
    fn drawing_outside_the_clip_does_nothing() {
        let mut pixels = vec![0; 4 * 4];
        let mut canvas = Canvas {
            pixels: &mut pixels,
            width: 4,
            height: 4,
        };
        let clip = Clip {
            x0: 0,
            y0: 2,
            x1: 4,
            y1: 4,
        };
        canvas.blend_rect(-5, -5, 20, 6, Color::rgba(255, 255, 255, 255), clip);
        assert!(pixels.iter().all(|&p| p == 0));
    }
}
