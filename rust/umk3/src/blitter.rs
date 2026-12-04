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
