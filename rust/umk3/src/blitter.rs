//! The Midway T/W-unit DMA blitter, ported from MAME's midtunit_v.cpp
//! (dma_w and the templated dma_draw), BSD-3-Clause, copyright-holders
//! Alex Pasadyn, Zsolt Vasvari, Ernesto Corvi, Aaron Giles.
//!
//! MAME instantiates one draw routine per (bpp, xflip, skip, scale, zero op,
//! nonzero op); here they are one function with the choices as arguments.

pub const XPOSMASK: i32 = 0x3ff;
pub const YPOSMASK: i32 = 0x1ff;

// Register numbers (MAME's DMA_* enum).
pub const LRSKIP: usize = 0;
pub const COMMAND: usize = 1;
pub const OFFSETLO: usize = 2;
pub const OFFSETHI: usize = 3;
pub const XSTART: usize = 4;
pub const YSTART: usize = 5;
pub const WIDTH: usize = 6;
pub const HEIGHT: usize = 7;
pub const PALETTE: usize = 8;
pub const COLOR: usize = 9;
pub const SCALE_X: usize = 10;
pub const SCALE_Y: usize = 11;
pub const TOPCLIP: usize = 12;
pub const BOTCLIP: usize = 13;
pub const CONFIG: usize = 15;
pub const LEFTCLIP: usize = 16;
pub const RIGHTCLIP: usize = 17;

/// What to do with a source pixel.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PixOp {
    Skip,
    Color,
    Copy,
}

/// One blit's parameters (MAME's dma_state).
struct State {
    offset: u32,
    xpos: i32,
    ypos: i32,
    width: i32,
    height: i32,
    palette: u16,
    color: u16,
    yflip: bool,
    preskip: u32,
    postskip: u32,
    xstep: i32,
    ystep: i32,
    topclip: i32,
    botclip: i32,
    leftclip: i32,
    rightclip: i32,
    startskip: i32,
    endskip: i32,
}

/// `o` bits into `rom`, `mask` wide (MAME's EXTRACTGEN). Reads past the end
/// return zero bits.
fn extract(rom: &[u8], o: u32, mask: u32) -> u32 {
    let b = (o >> 3) as usize;
    let lo = *rom.get(b).unwrap_or(&0) as u32;
    let hi = *rom.get(b + 1).unwrap_or(&0) as u32;
    ((lo | hi << 8) >> (o & 7)) & mask
}

/// Start the blit the command register describes, drawing into `vram`
/// (MAME's layout: 512 entries per row). Returns the pixel count MAME uses
/// for the blit's duration (41 ns each).
pub fn execute(regs: &[u16; 18], rom: &[u8], vram: &mut [u16]) -> u32 {
    let command = regs[COMMAND];
    let bpp = (command >> 12) & 7;
    let mut s = State {
        offset: 0,
        xpos: regs[XSTART] as i32 & XPOSMASK,
        ypos: regs[YSTART] as i32 & YPOSMASK,
        width: regs[WIDTH] as i32 & 0x3ff,
        height: regs[HEIGHT] as i32 & 0x3ff,
        palette: regs[PALETTE] & 0x7f00,
        color: regs[COLOR] & 0xff,
        yflip: command & 0x20 != 0,
        preskip: (command as u32 >> 8) & 3,
        postskip: (command as u32 >> 10) & 3,
        xstep: if regs[SCALE_X] != 0 { regs[SCALE_X] as i32 } else { 0x100 },
        ystep: if regs[SCALE_Y] != 0 { regs[SCALE_Y] as i32 } else { 0x100 },
        topclip: regs[TOPCLIP] as i32 & 0x1ff,
        botclip: regs[BOTCLIP] as i32 & 0x1ff,
        leftclip: regs[LEFTCLIP] as i32 & 0x3ff,
        rightclip: regs[RIGHTCLIP] as i32 & 0x3ff,
        startskip: 0,
        endskip: 0,
    };

    let mut gfxoffset = regs[OFFSETLO] as u32 | (regs[OFFSETHI] as u32) << 16;
    // Mode C draws no source pixels.
    if command & 0x0f == 0x0c {
        gfxoffset = 0;
    }
    // W-unit: large graphics ROM, so no 0x2000000 adjustment.
    if gfxoffset >= 0xf800_0000 {
        gfxoffset -= 0xf800_0000;
    }
    if gfxoffset >= 0x1000_0000 {
        return 0; // out of range: nothing drawn, done at once
    }
    s.offset = gfxoffset;
    if std::env::var_os("UMK3_BLITLOG").is_some() {
        eprintln!(
            "BLIT cmd={command:04X} off={gfxoffset:08X} pos=({},{}) w={} h={} clip=({},{})-({},{}) pal={:04X} col={:04X} lrskip={:04X} scale={:04X},{:04X} cfg={:04X}",
            s.xpos, s.ypos, s.width, s.height, s.leftclip, s.topclip, s.rightclip, s.botclip,
            regs[PALETTE], regs[COLOR], regs[LRSKIP], regs[SCALE_X], regs[SCALE_Y], regs[CONFIG]
        );
    }

    if command & 0x40 != 0 {
        s.startskip = (regs[LRSKIP] & 0xff) as i32;
        s.endskip = (regs[LRSKIP] >> 8) as i32;
    } else {
        s.startskip = 0;
        s.endskip = regs[LRSKIP] as i32;
    }

    // Draw routine table: low four command bits pick the ops, bit 4 xflip.
    let mode = command & 0x0f;
    let zero = if mode & 4 != 0 {
        PixOp::Color
    } else if mode & 1 != 0 {
        PixOp::Copy
    } else {
        PixOp::Skip
    };
    let nonzero = if mode & 8 != 0 {
        PixOp::Color
    } else if mode & 2 != 0 {
        PixOp::Copy
    } else {
        PixOp::Skip
    };
    let xflip = command & 0x10 != 0;
    let skip = command & 0x80 != 0;
    let bits = if bpp == 0 { 8 } else { bpp as u32 };

    if s.xstep == 0x100 && s.ystep == 0x100 {
        if mode != 0 {
            draw(&s, rom, vram, bits, xflip, skip, false, zero, nonzero);
        }
        (s.width * s.height) as u32
    } else {
        if mode != 0 {
            draw(&s, rom, vram, bits, xflip, skip, true, zero, nonzero);
        }
        (((s.width << 8) / s.xstep) * ((s.height << 8) / s.ystep)) as u32
    }
}

#[allow(clippy::too_many_arguments)]
fn draw(s: &State, base: &[u8], vram: &mut [u16], bpp: u32, xflip: bool, skip: bool, scale: bool, zero: PixOp, nonzero: PixOp) {
    let height = s.height << 8;
    let mut offset = s.offset;
    let pal = s.palette;
    let color = pal | s.color;
    let mut sy = s.ypos;
    let mut iy = 0i32;
    let mask = (1u32 << bpp) - 1;
    let xstep = if scale { s.xstep } else { 0x100 };
    let (mut pre, mut post) = (0i32, 0i32);
    // What a zero source pixel writes (it is the same for every pixel).
    let zval = match zero {
        PixOp::Skip => None,
        PixOp::Color => Some(color),
        PixOp::Copy => Some(pal),
    };

    while iy < height {
        let startskip = s.startskip << 8;
        let mut width = s.width << 8;
        let mut sx = s.xpos;
        let mut ix = 0i32;
        let mut o = offset;

        if skip {
            let value = extract(base, o, 0xff) as i32;
            o += 8;
            pre = (value & 0x0f) << (s.preskip + 8);
            let tx = pre / xstep;
            sx = if xflip { (sx - tx) & XPOSMASK } else { (sx + tx) & XPOSMASK };
            ix += tx * xstep;
            post = ((value >> 4) & 0x0f) << (s.postskip + 8);
            width -= post;
        }

        if sy >= s.topclip && sy <= s.botclip {
            if ix < startskip {
                let tx = ((startskip - ix) / xstep) * xstep;
                ix += tx;
                o = o.wrapping_add(((tx >> 8) as u32).wrapping_mul(bpp));
            }
            if (width >> 8) > s.width - s.endskip {
                width = (s.width - s.endskip) << 8;
            }
            let row = (sy * 512) as usize;
            if !scale && ix < width && span(base, vram, row, sx, o, (width - ix + 0xff) >> 8, s, bpp, mask, xflip, zval, nonzero, pal, color) {
                // drawn
            } else {
                while ix < width {
                    if sx >= s.leftclip && sx <= s.rightclip {
                        let pixel = extract(base, o, mask) as u16;
                        let op = if pixel != 0 { nonzero } else { zero };
                        let v = match op {
                            PixOp::Skip => None,
                            PixOp::Color => Some(color),
                            PixOp::Copy => Some(pixel | pal),
                        };
                        if let (Some(v), Some(d)) = (v, vram.get_mut(row + sx as usize)) {
                            *d = v;
                        }
                    }
                    sx = if xflip { (sx - 1) & XPOSMASK } else { (sx + 1) & XPOSMASK };
                    if !scale {
                        ix += 0x100;
                        o = o.wrapping_add(bpp);
                    } else {
                        let tx = ix >> 8;
                        ix += xstep;
                        let tx = (ix >> 8) - tx;
                        o = o.wrapping_add(bpp.wrapping_mul(tx as u32));
                    }
                }
            }
        }

        // next row
        sy = if s.yflip { (sy - 1) & YPOSMASK } else { (sy + 1) & YPOSMASK };
        if !scale {
            iy += 0x100;
            let mut width = s.width;
            if skip {
                offset = offset.wrapping_add(8);
                width -= (pre + post) >> 8;
                if width > 0 {
                    offset = offset.wrapping_add(width as u32 * bpp);
                }
            } else {
                offset = offset.wrapping_add((width as u32).wrapping_mul(bpp));
            }
        } else {
            let ty = iy >> 8;
            iy += s.ystep;
            let mut ty = (iy >> 8) - ty;
            if !skip {
                offset = offset.wrapping_add((ty * s.width) as u32 * bpp);
            } else if ty != 0 {
                ty -= 1;
                let mut o = offset + 8;
                let width = s.width - ((pre + post) >> 8);
                if width > 0 {
                    o += width as u32 * bpp;
                }
                while ty != 0 {
                    ty -= 1;
                    let value = extract(base, o, 0xff) as i32;
                    o += 8;
                    pre = (value & 0x0f) << s.preskip;
                    post = ((value >> 4) & 0x0f) << s.postskip;
                    let width = s.width - pre - post;
                    if width > 0 {
                        o += width as u32 * bpp;
                    }
                }
                offset = o;
            }
        }
    }
}

/// One unscaled row of `n` pixels from source bit `o`, starting at `sx` and
/// stepping by one (down if `xflip`), when that is simple: X does not wrap
/// at XPOSMASK, and the source and destination of the visible part are in
/// range. Then the visible pixels are the run between the clip edges and
/// no per-pixel checks are needed. Returns false (nothing done) otherwise;
/// the caller then runs the general loop.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn span(
    base: &[u8], vram: &mut [u16], row: usize, sx: i32, o: u32, n: i32, s: &State, bpp: u32, mask: u32,
    xflip: bool, zval: Option<u16>, nonzero: PixOp, pal: u16, color: u16,
) -> bool {
    // Pixel k (0..n) lands at sx + k (or sx - k) with no wrap.
    let (k0, k1) = if !xflip {
        if sx + n - 1 > XPOSMASK {
            return false;
        }
        ((s.leftclip - sx).max(0), (s.rightclip - sx).min(n - 1))
    } else {
        if sx - (n - 1) < 0 {
            return false;
        }
        ((sx - s.rightclip).max(0), (sx - s.leftclip).min(n - 1))
    };
    if k0 > k1 {
        return true; // all clipped
    }
    // Source bits read: up to o + k1*bpp + 15 (extract reads two bytes).
    let first = o as u64 + k0 as u64 * bpp as u64;
    let last = o as u64 + k1 as u64 * bpp as u64;
    if (last >> 3) + 1 >= base.len() as u64 {
        return false;
    }
    let dhi = if !xflip { sx + k1 } else { sx - k0 };
    if row + dhi as usize >= vram.len() {
        return false;
    }
    let d = if !xflip { row + (sx + k0) as usize } else { row + (sx - k0) as usize };
    let n = (k1 - k0 + 1) as usize;
    let a = (base, &mut *vram, first as usize, d, n, bpp as usize, mask, pal, color);
    // One loop per (direction, nonzero op, zero op), like MAME's templates.
    match (xflip, nonzero, zval) {
        (_, PixOp::Skip, None) => {}
        (false, PixOp::Skip, Some(z)) => run::<false, 0>(a, Some(z)),
        (false, PixOp::Color, z) => run::<false, 1>(a, z),
        (false, PixOp::Copy, z) => run::<false, 2>(a, z),
        (true, PixOp::Skip, Some(z)) => run::<true, 0>(a, Some(z)),
        (true, PixOp::Color, z) => run::<true, 1>(a, z),
        (true, PixOp::Copy, z) => run::<true, 2>(a, z),
    }
    true
}

type SpanArgs<'a> = (&'a [u8], &'a mut [u16], usize, usize, usize, usize, u32, u16, u16);

/// The pixels of a checked span (see `span`): NZ is the nonzero op
/// (0 skip, 1 colour, 2 copy), `zval` what a zero pixel writes.
#[inline(always)]
fn run<const XF: bool, const NZ: u8>((base, vram, mut o, mut d, n, bpp, mask, pal, color): SpanArgs, zval: Option<u16>) {
    for _ in 0..n {
        // SAFETY: span checked that the last pixel's two source bytes are
        // in `base` and that the destination run is in `vram`.
        let pixel = unsafe {
            let b = o >> 3;
            let lo = *base.get_unchecked(b) as u32;
            let hi = *base.get_unchecked(b + 1) as u32;
            (((lo | hi << 8) >> (o & 7)) & mask) as u16
        };
        let v = if pixel != 0 {
            match NZ {
                0 => None,
                1 => Some(color),
                _ => Some(pixel | pal),
            }
        } else {
            zval
        };
        if let Some(v) = v {
            unsafe { *vram.get_unchecked_mut(d) = v };
        }
        o += bpp;
        d = if XF { d.wrapping_sub(1) } else { d + 1 };
    }
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn draw_ref(s: &State, base: &[u8], vram: &mut [u16], bpp: u32, xflip: bool, skip: bool, scale: bool, zero: PixOp, nonzero: PixOp) {
    let height = s.height << 8;
    let mut offset = s.offset;
    let pal = s.palette;
    let color = pal | s.color;
    let mut sy = s.ypos;
    let mut iy = 0i32;
    let mask = (1u32 << bpp) - 1;
    let xstep = if scale { s.xstep } else { 0x100 };
    let (mut pre, mut post) = (0i32, 0i32);

    while iy < height {
        let startskip = s.startskip << 8;
        let mut width = s.width << 8;
        let mut sx = s.xpos;
        let mut ix = 0i32;
        let mut o = offset;

        if skip {
            let value = extract(base, o, 0xff) as i32;
            o += 8;
            pre = (value & 0x0f) << (s.preskip + 8);
            let tx = pre / xstep;
            sx = if xflip { (sx - tx) & XPOSMASK } else { (sx + tx) & XPOSMASK };
            ix += tx * xstep;
            post = ((value >> 4) & 0x0f) << (s.postskip + 8);
            width -= post;
        }

        if sy >= s.topclip && sy <= s.botclip {
            if ix < startskip {
                let tx = ((startskip - ix) / xstep) * xstep;
                ix += tx;
                o = o.wrapping_add(((tx >> 8) as u32).wrapping_mul(bpp));
            }
            if (width >> 8) > s.width - s.endskip {
                width = (s.width - s.endskip) << 8;
            }
            let row = (sy * 512) as usize;
            while ix < width {
                if sx >= s.leftclip && sx <= s.rightclip {
                    let pixel = extract(base, o, mask) as u16;
                    let op = if pixel != 0 { nonzero } else { zero };
                    let v = match op {
                        PixOp::Skip => None,
                        PixOp::Color => Some(color),
                        PixOp::Copy => Some(pixel | pal),
                    };
                    if let (Some(v), Some(d)) = (v, vram.get_mut(row + sx as usize)) {
                        *d = v;
                    }
                }
                sx = if xflip { (sx - 1) & XPOSMASK } else { (sx + 1) & XPOSMASK };
                if !scale {
                    ix += 0x100;
                    o = o.wrapping_add(bpp);
                } else {
                    let tx = ix >> 8;
                    ix += xstep;
                    let tx = (ix >> 8) - tx;
                    o = o.wrapping_add(bpp.wrapping_mul(tx as u32));
                }
            }
        }

        // next row
        sy = if s.yflip { (sy - 1) & YPOSMASK } else { (sy + 1) & YPOSMASK };
        if !scale {
            iy += 0x100;
            let mut width = s.width;
            if skip {
                offset = offset.wrapping_add(8);
                width -= (pre + post) >> 8;
                if width > 0 {
                    offset = offset.wrapping_add(width as u32 * bpp);
                }
            } else {
                offset = offset.wrapping_add((width as u32).wrapping_mul(bpp));
            }
        } else {
            let ty = iy >> 8;
            iy += s.ystep;
            let mut ty = (iy >> 8) - ty;
            if !skip {
                offset = offset.wrapping_add((ty * s.width) as u32 * bpp);
            } else if ty != 0 {
                ty -= 1;
                let mut o = offset + 8;
                let width = s.width - ((pre + post) >> 8);
                if width > 0 {
                    o += width as u32 * bpp;
                }
                while ty != 0 {
                    ty -= 1;
                    let value = extract(base, o, 0xff) as i32;
                    o += 8;
                    pre = (value & 0x0f) << s.preskip;
                    post = ((value >> 4) & 0x0f) << s.postskip;
                    let width = s.width - pre - post;
                    if width > 0 {
                        o += width as u32 * bpp;
                    }
                }
                offset = o;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 16) as u32
        }
        fn upto(&mut self, n: u32) -> i32 {
            (self.next() % n) as i32
        }
    }

    /// The fast row path draws exactly what MAME's per-pixel loop draws.
    #[test]
    fn draw_matches_reference() {
        let mut r = Rng(0x9e37_79b9_7f4a_7c15);
        let rom: Vec<u8> = (0..4096).map(|_| r.next() as u8).collect();
        let ops = [PixOp::Skip, PixOp::Color, PixOp::Copy];
        let mut a = vec![0u16; 512 * 512 * 2];
        let mut b = a.clone();
        for _ in 0..30_000 {
            let edge = r.upto(4) == 0;
            let s = State {
                offset: if edge { 4096 * 8 - r.upto(4000) as u32 } else { r.upto(8000) as u32 },
                xpos: if edge { r.upto(1024) } else { r.upto(600) },
                ypos: r.upto(512),
                width: r.upto(if edge { 600 } else { 80 }),
                height: r.upto(6),
                palette: (r.next() as u16) & 0x7f00,
                color: (r.next() as u16) & 0xff,
                yflip: r.upto(2) == 0,
                preskip: r.upto(4) as u32,
                postskip: r.upto(4) as u32,
                xstep: if r.upto(4) == 0 { 0x40 + r.upto(0x200) } else { 0x100 },
                ystep: if r.upto(4) == 0 { 0x40 + r.upto(0x200) } else { 0x100 },
                topclip: r.upto(512),
                botclip: r.upto(512),
                leftclip: r.upto(1024),
                rightclip: r.upto(1024),
                startskip: r.upto(40),
                endskip: r.upto(40),
            };
            let bpp = 1 + r.upto(8) as u32;
            let xflip = r.upto(2) == 0;
            let skip = r.upto(3) == 0;
            let scale = s.xstep != 0x100 || s.ystep != 0x100;
            let zero = ops[r.upto(3) as usize];
            let nonzero = ops[r.upto(3) as usize];
            a.fill(0);
            b.fill(0);
            draw(&s, &rom, &mut a, bpp, xflip, skip, scale, zero, nonzero);
            draw_ref(&s, &rom, &mut b, bpp, xflip, skip, scale, zero, nonzero);
            assert!(a == b, "mismatch at x={} w={} bpp={bpp} xflip={xflip} skip={skip}", s.xpos, s.width);
        }
    }
}
