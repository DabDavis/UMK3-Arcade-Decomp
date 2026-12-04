//! Graphics instructions: FILL and PIXBLT B (MAME 34010gfx.hxx).
//!
//! MAME draws the whole operation the first time the instruction runs, sets
//! the P flag, and then "eats" the cycles, re-running the instruction in later
//! timeslices (PC rewound, P set) until they are spent. Only then does it
//! clear P and advance SADDR/DADDR. With `gfx_split` set, the interpreter
//! mirrors that in two steps (draw + rewind, then complete) so a lockstep
//! comparison can follow MAME through the in-between states.

use crate::{x_of, xy, y_of, Cpu, Bus, Fault, Op, ST_P, ST_V};

const PIXELSIZE_LOOKUP: [u32; 32] = [0, 0, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4];
const PIXEL_OP_TIMING: [u64; 33] = [2, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 5, 5, 6, 5, 5, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2];

/// MAME's pixel_opNN(dstpix, mask, srcpix), including its quirks (13 == 11).
fn pixel_op(rop: u32, dst: u32, mask: u32, src: u32) -> u32 {
    match rop {
        1 => src & dst,
        2 => src & !dst,
        3 => 0,
        4 => (src | !dst) & mask,
        5 => !(src ^ dst) & mask,
        6 => !dst & mask,
        7 => !(src | dst) & mask,
        8 => (src | dst) & mask,
        9 => dst & mask,
        10 => (src ^ dst) & mask,
        11 | 13 => (!src & dst) & mask,
        12 => mask,
        14 => !(src & dst) & mask,
        15 => src ^ mask,
        16 => src.wrapping_add(dst) & mask,
        17 => {
            let t = src.wrapping_add(dst & mask) as i32;
            if t > mask as i32 {
                mask
            } else {
                t as u32
            }
        }
        18 => dst.wrapping_sub(src) & mask,
        19 => {
            let t = src.wrapping_sub(dst & mask) as i32;
            if t < 0 {
                0
            } else {
                t as u32
            }
        }
        20 => {
            let d = dst & mask;
            if src > d {
                src
            } else {
                d
            }
        }
        21 => {
            let d = dst & mask;
            if src < d {
                src
            } else {
                d
            }
        }
        _ => src,
    }
}

struct Mode {
    bpp: u32,
    rop: u32,
    trans: bool,
    timing: u64,
}

impl Cpu {
    fn gfx_mode(&self) -> Mode {
        let bpp = 1 << PIXELSIZE_LOOKUP[(self.io[crate::ioreg::PSIZE] & 0x1f) as usize];
        let ctl = self.io[crate::ioreg::CONTROL];
        let trans = ctl & 0x20 != 0;
        let rop = ((ctl >> 10) & 0x1f) as u32;
        let timing = match (rop, trans) {
            (0, false) => 2,
            (0, true) => 4,
            (r, false) => PIXEL_OP_TIMING[r as usize],
            (r, true) => 2 + PIXEL_OP_TIMING[r as usize],
        };
        Mode { bpp, rop, trans, timing }
    }

    /// The instruction at PC is a FILL/PIXBLT left half-done (P set, PC rewound).
    pub fn gfx_pending(&mut self, bus: &mut impl Bus) -> bool {
        if self.st & ST_P == 0 {
            return false;
        }
        let pc = self.pc;
        let op = self.rdw(bus, pc) as u16;
        is_gfx(crate::OPTABLE[(op >> 4) as usize].0)
    }

    pub(crate) fn gfx_op(&mut self, bus: &mut impl Bus, kind: Op, op: u16) {
        use Op::*;
        if !matches!(kind, FillL | FillXy | PixbltBL | PixbltBXy) {
            self.pc = self.ppc;
            self.fault = Some(Fault::Unimplemented { pc: self.ppc, op, what: "graphics instruction" });
            return;
        }
        let linear = matches!(kind, FillL | PixbltBL);
        if self.st & ST_P == 0 {
            let drew = if matches!(kind, FillL | FillXy) { self.fill(bus, linear) } else { self.pixblt_b(bus, linear) };
            if !drew {
                return; // clipped away, or window-hit mode
            }
            if self.gfx_split {
                self.pc = self.ppc;
                return;
            }
        }
        // eat cycles: complete
        self.cycles += self.gfxcycles;
        self.st &= !ST_P;
        let rows = y_of(self.breg(7)) as i32;
        if matches!(kind, PixbltBL | PixbltBXy) {
            let v = (self.breg(0)).wrapping_add(rows.wrapping_mul(self.breg(1)));
            self.regs[30] = v;
        }
        if linear {
            let v = self.breg(2).wrapping_add(rows.wrapping_mul(self.breg(3)));
            self.regs[28] = v;
        } else {
            let d = self.breg(2);
            self.regs[28] = xy(x_of(d), y_of(d).wrapping_add(rows as i16));
        }
    }

    /// apply_window(): clip dst/dx/dy (and the source address) to the window.
    fn apply_window(&mut self, srcbpp: u32, saddr: Option<&mut u32>, dst: &mut (i32, i32), dx: &mut i32, dy: &mut i32) -> u64 {
        let wc = self.window_checking();
        if wc == 0 {
            return 0;
        }
        let (mut sx, mut sy) = *dst;
        let mut ex = sx + *dx - 1;
        let mut ey = sy + *dy - 1;
        let mut cycles = 3;
        let (wsx, wsy) = self.wstart();
        let (wex, wey) = self.wend();
        self.st &= !ST_V;
        if wc == 1 {
            self.st |= ST_V;
        }
        let mut src_adj = 0u32;
        let diff = wsx as i32 - sx;
        if diff > 0 {
            src_adj = src_adj.wrapping_add((diff as u32).wrapping_mul(srcbpp));
            sx += diff;
            self.st |= ST_V;
        }
        let diff = ex - wex as i32;
        if diff > 0 {
            ex -= diff;
            self.st |= ST_V;
        }
        let diff = wsy as i32 - sy;
        if diff > 0 {
            src_adj = src_adj.wrapping_add((diff as u32).wrapping_mul(self.convsp));
            sy += diff;
            self.st |= ST_V;
        }
        let diff = ey - wey as i32;
        if diff > 0 {
            ey -= diff;
            self.st |= ST_V;
        }
        if let Some(s) = saddr {
            *s = s.wrapping_add(src_adj);
        }
        if *dx != ex - sx + 1 || *dy != ey - sy + 1 {
            cycles += if dst.0 != sx || dst.1 != sy { 11 } else { 3 };
        } else if dst.0 != sx || dst.1 != sy {
            cycles += 7;
        }
        *dst = (sx, sy);
        *dx = ex - sx + 1;
        *dy = ey - sy + 1;
        cycles
    }

    /// Common setup. Returns (daddr, dx, dy) or None if nothing is drawn.
    fn gfx_setup(&mut self, bus: &mut impl Bus, linear: bool, srcbpp: u32, mut saddr: Option<&mut u32>, bpp: u32) -> Option<(u32, i32, i32)> {
        let _ = bus;
        let dydx = self.breg(7);
        let mut dx = x_of(dydx) as i32;
        let mut dy = y_of(dydx) as i32;
        self.gfxcycles = 4;
        let mut dst = (0, 0);
        let mut daddr = if !linear {
            let d = self.breg(2);
            dst = (x_of(d) as i32, y_of(d) as i32);
            self.gfxcycles += 2 + self.apply_window(srcbpp, saddr.as_deref_mut(), &mut dst, &mut dx, &mut dy);
            self.dxytol(xy(dst.0 as i16, dst.1 as i16))
        } else {
            self.breg(2) as u32
        };
        daddr &= !(bpp - 1);
        if dx <= 0 || dy <= 0 {
            return None;
        }
        if self.window_checking() == 1 && !linear {
            self.st &= !ST_V;
            self.regs[28] = xy(dst.0 as i16, dst.1 as i16);
            self.regs[23] = xy(dx as i16, dy as i16);
            self.io[crate::ioreg::INTPEND] |= crate::WV;
            self.check_interrupt(bus);
            return None;
        }
        Some((daddr, dx, dy))
    }

    fn partials(daddr: u32, dx: i32, bpp: u32) -> (i32, i32, i32) {
        let ppw = (16 / bpp) as i32;
        let mut left = (ppw - ((daddr & 15) / bpp) as i32) & (ppw - 1);
        let mut right = ((daddr.wrapping_add((dx as u32).wrapping_mul(bpp)) & 15) / bpp) as i32;
        let mut full = dx - left - right;
        if full < 0 {
            left = dx;
            right = 0;
            full = 0;
        } else {
            full /= ppw;
        }
        (left, right, full)
    }

    #[inline]
    fn gfx_pixel(m: &Mode, dstword: &mut u16, dstmask: u16, color: u32) {
        let mut pixel = (color as u16) & dstmask;
        if m.rop != 0 {
            pixel = pixel_op(m.rop, *dstword as u32, dstmask as u32, pixel as u32) as u16;
        }
        if !m.trans || pixel != 0 {
            *dstword = (*dstword & !dstmask) | pixel;
        }
    }

    /// Word access for FILL/PIXBLT. With DPYCTL SRT set, MAME turns each one
    /// into a VRAM shift-register transfer (shiftreg_r / shiftreg_w); a write
    /// ignores its data.
    fn gfx_rd(&mut self, bus: &mut impl Bus, a: u32) -> u16 {
        if self.io[crate::ioreg::DPYCTL] & 0x0800 == 0 {
            return self.rdw(bus, a) as u16;
        }
        let mut sr = std::mem::take(&mut self.shiftreg);
        if !bus.to_shiftreg(a, &mut sr) {
            self.fault = Some(Fault::Unimplemented { pc: self.ppc, op: 0, what: "shift-register read" });
        }
        self.shiftreg = sr;
        self.shiftreg[0]
    }

    /// FILL's word read: with SRT set MAME uses dummy_shiftreg_r, which does
    /// no transfer (the shift register keeps what the game loaded, e.g. a
    /// blank row FILL then copies over the screen).
    fn fill_rd(&mut self, bus: &mut impl Bus, a: u32) -> u16 {
        if self.io[crate::ioreg::DPYCTL] & 0x0800 == 0 {
            return self.rdw(bus, a) as u16;
        }
        self.shiftreg[0]
    }

    fn gfx_wr(&mut self, bus: &mut impl Bus, a: u32, d: u16) {
        if self.io[crate::ioreg::DPYCTL] & 0x0800 == 0 {
            return self.wrw(bus, a, d as u32);
        }
        let sr = std::mem::take(&mut self.shiftreg);
        if !bus.from_shiftreg(a, &sr) {
            self.fault = Some(Fault::Unimplemented { pc: self.ppc, op: 0, what: "shift-register write" });
        }
        self.shiftreg = sr;
    }

    fn fill(&mut self, bus: &mut impl Bus, linear: bool) -> bool {
        let m = self.gfx_mode();
        let Some((mut daddr, dx, dy)) = self.gfx_setup(bus, linear, 0, None, m.bpp) else { return false };
        let (left, right, full) = Self::partials(daddr, dx, m.bpp);
        let ppw = 16 / m.bpp;
        let pmask: u32 = (1u32 << m.bpp) - 1;
        let color = self.breg(9) as u32;
        let words = full as u64 + (left != 0) as u64 + (right != 0) as u64;
        self.gfxcycles += 2;
        self.st |= ST_P;
        for _ in 0..dy {
            let mut dw = daddr >> 4;
            self.gfxcycles += words * m.timing;
            if left != 0 {
                let mut word = self.fill_rd(bus, dw << 4);
                let mut mask = (pmask << (daddr & 15)) as u16;
                for _ in 0..left {
                    Self::gfx_pixel(&m, &mut word, mask, color);
                    mask = ((mask as u32) << m.bpp) as u16;
                }
                self.gfx_wr(bus, dw << 4, word);
                dw = dw.wrapping_add(1);
            }
            for _ in 0..full {
                let mut word = if m.rop != 0 || m.trans { self.fill_rd(bus, dw << 4) } else { 0 };
                let mut mask = pmask as u16;
                for _ in 0..ppw {
                    Self::gfx_pixel(&m, &mut word, mask, color);
                    mask = ((mask as u32) << m.bpp) as u16;
                }
                self.gfx_wr(bus, dw << 4, word);
                dw = dw.wrapping_add(1);
            }
            if right != 0 {
                let mut word = self.fill_rd(bus, dw << 4);
                let mut mask = pmask as u16;
                for _ in 0..right {
                    Self::gfx_pixel(&m, &mut word, mask, color);
                    mask = ((mask as u32) << m.bpp) as u16;
                }
                self.gfx_wr(bus, dw << 4, word);
            }
            daddr = daddr.wrapping_add(self.breg(3) as u32);
        }
        true
    }

    fn pixblt_b(&mut self, bus: &mut impl Bus, linear: bool) -> bool {
        let m = self.gfx_mode();
        let mut saddr = self.breg(0) as u32;
        let Some((mut daddr, dx, dy)) = self.gfx_setup(bus, linear, 1, Some(&mut saddr), m.bpp) else { return false };
        let (left, right, full) = Self::partials(daddr, dx, m.bpp);
        let ppw = 16 / m.bpp;
        let pmask: u32 = (1u32 << m.bpp) - 1;
        let (c0, c1) = (self.breg(8) as u32, self.breg(9) as u32);
        let fw = full as u64 + (left != 0) as u64 + (right != 0) as u64;
        self.gfxcycles += (fw * m.timing + fw * m.bpp as u64 / 16 * 2) * dy as u64 + 2;
        self.st |= ST_P;
        for _ in 0..dy {
            let mut sw = saddr >> 4;
            let mut dw = daddr >> 4;
            let mut src = self.gfx_rd(bus, sw << 4);
            sw = sw.wrapping_add(1);
            let mut smask: u16 = 1 << (saddr & 15);
            let mut run = |cpu: &mut Cpu, bus: &mut _, word: &mut u16, mut mask: u16, n: u32| {
                for _ in 0..n {
                    let color = if src & smask != 0 { c1 } else { c0 };
                    Self::gfx_pixel(&m, word, mask, color);
                    smask <<= 1;
                    if smask == 0 {
                        src = cpu.gfx_rd(bus, sw << 4);
                        sw = sw.wrapping_add(1);
                        smask = 1;
                    }
                    mask = ((mask as u32) << m.bpp) as u16;
                }
            };
            if left != 0 {
                let mut word = self.gfx_rd(bus, dw << 4);
                run(self, bus, &mut word, (pmask << (daddr & 15)) as u16, left as u32);
                self.gfx_wr(bus, dw << 4, word);
                dw = dw.wrapping_add(1);
            }
            for _ in 0..full {
                let mut word = if m.rop != 0 || m.trans { self.gfx_rd(bus, dw << 4) } else { 0 };
                run(self, bus, &mut word, pmask as u16, ppw);
                self.gfx_wr(bus, dw << 4, word);
                dw = dw.wrapping_add(1);
            }
            if right != 0 {
                let mut word = self.gfx_rd(bus, dw << 4);
                run(self, bus, &mut word, pmask as u16, right as u32);
                self.gfx_wr(bus, dw << 4, word);
            }
            saddr = saddr.wrapping_add(self.breg(1) as u32);
            daddr = daddr.wrapping_add(self.breg(3) as u32);
        }
        true
    }
}

pub(crate) fn is_gfx(kind: Op) -> bool {
    use Op::*;
    matches!(kind, FillL | FillXy | Line | PixbltBL | PixbltBXy | PixbltLL | PixbltLXy | PixbltXyL | PixbltXyXy)
}
