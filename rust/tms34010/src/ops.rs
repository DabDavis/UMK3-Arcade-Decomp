//! The instructions, one method per opcode kind (from `Cpu::execute`).
//! Each takes the opcode word and its table entry, so code that knows them
//! in advance (the recompiler) can call one with constants.

use super::*;
use optable::Op::{self, *};

impl Cpu {
    // ---------------------------------------------------- X/Y operations
    /// AddXy
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_add_xy(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let a = self.r(b, rs);
        let d = self.r(b, rd);
        let (x, y) = (x_of(d).wrapping_add(x_of(a)), y_of(d).wrapping_add(y_of(a)));
        self.set(b, rd, xy(x, y));
        self.clr(ST_N | ST_C | ST_Z | ST_V);
        self.put(ST_N, x == 0);
        self.put(ST_C, (y as u16) & 0x8000 != 0);
        self.put(ST_Z, y == 0);
        self.put(ST_V, (x as u16) & 0x8000 != 0);
        self.cyc(1);
    }

    /// SubXy
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_sub_xy(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let a = self.r(b, rs);
        let d = self.r(b, rd);
        self.clr(ST_N | ST_C | ST_Z | ST_V);
        self.put(ST_N, x_of(a) == x_of(d));
        self.put(ST_C, y_of(a) > y_of(d));
        self.put(ST_Z, y_of(a) == y_of(d));
        self.put(ST_V, x_of(a) > x_of(d));
        self.set(b, rd, xy(x_of(d).wrapping_sub(x_of(a)), y_of(d).wrapping_sub(y_of(a))));
        self.cyc(1);
    }

    /// CmpXy
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_cmp_xy(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let a = self.r(b, rd);
        let s = self.r(b, rs);
        self.clr(ST_N | ST_C | ST_Z | ST_V);
        let res = x_of(a).wrapping_sub(x_of(s));
        self.put(ST_N, res == 0);
        self.put(ST_V, (res as u16) & 0x8000 != 0);
        let res = y_of(a).wrapping_sub(y_of(s));
        self.put(ST_Z, res == 0);
        self.put(ST_C, (res as u16) & 0x8000 != 0);
        self.cyc(1);
    }

    /// Cpw
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_cpw(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let v = self.r(b, rs);
        let (x, y) = (x_of(v), y_of(v));
        let (wsx, wsy) = self.wstart();
        let (wex, wey) = self.wend();
        let mut res = 0;
        if wsx > x {
            res |= 0x20;
        }
        if x > wex {
            res |= 0x40;
        }
        if wsy > y {
            res |= 0x80;
        }
        if y > wey {
            res |= 0x100;
        }
        self.clr(ST_V);
        self.set(b, rd, res);
        self.put(ST_V, res != 0);
        self.cyc(1);
    }

    /// Cvxyl
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_cvxyl(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let v = self.dxytol(self.r(b, rs));
        self.set(b, rd, v as i32);
        self.cyc(3);
    }

    /// Movx
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_movx(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let v = (self.r(b, rd) as u32 & 0xffff_0000) | (self.r(b, rs) as u32 & 0xffff);
        self.set(b, rd, v as i32);
        self.cyc(1);
    }

    /// Movy
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_movy(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let v = (self.r(b, rs) as u32 & 0xffff_0000) | (self.r(b, rd) as u32 & 0xffff);
        self.set(b, rd, v as i32);
        self.cyc(1);
    }

    // ------------------------------------------------- pixel transfers
    /// PixtRi
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_pixt_ri(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let (a, d) = (self.r(b, rd) as u32, self.r(b, rs) as u32);
        self.write_pixel(bus, a, d);
        self.cyc(2);
    }

    /// PixtRixy
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_pixt_rixy(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let dv = self.r(b, rd);
        if self.window_allows(dv) {
            let a = self.dxytol(dv);
            let d = self.r(b, rs) as u32;
            self.write_pixel(bus, a, d);
        }
        self.cyc(4);
    }

    /// PixtIr
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_pixt_ir(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let a = self.r(b, rs) as u32;
        let t = self.read_pixel(bus, a);
        self.clr(ST_V);
        self.set(b, rd, t as i32);
        self.put(ST_V, t != 0);
        self.cyc(4);
    }

    /// PixtIi
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_pixt_ii(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let a = self.r(b, rs) as u32;
        let p = self.read_pixel(bus, a);
        let d = self.r(b, rd) as u32;
        self.write_pixel(bus, d, p);
        self.cyc(4);
    }

    /// PixtIxyr
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_pixt_ixyr(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let a = self.sxytol(self.r(b, rs));
        let t = self.read_pixel(bus, a);
        self.clr(ST_V);
        self.set(b, rd, t as i32);
        self.put(ST_V, t != 0);
        self.cyc(6);
    }

    /// PixtIxyixy
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_pixt_ixyixy(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let dv = self.r(b, rd);
        if self.window_allows(dv) {
            let a = self.dxytol(dv);
            let s = self.sxytol(self.r(b, rs));
            let p = self.read_pixel(bus, s);
            self.write_pixel(bus, a, p);
        }
        self.cyc(7);
    }

    /// Drav
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_drav(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let dv = self.r(b, rd);
        if self.window_allows(dv) {
            let a = self.dxytol(dv);
            let c = self.breg(9) as u32;
            self.write_pixel(bus, a, c);
        }
        let s = self.r(b, rs);
        let d = self.r(b, rd);
        self.set(b, rd, xy(x_of(d).wrapping_add(x_of(s)), y_of(d).wrapping_add(y_of(s))));
        self.cyc(4);
    }

    /// FillL | FillXy | Line | PixbltBL | PixbltBXy | PixbltLL | PixbltLXy | PixbltXyL | PixbltXyXy
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_fill_l(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        self.gfx_op(bus, kind, op);
    }

    // ------------------------------------------------------ arithmetic
    /// Abs
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_abs(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let d = self.r(b, rd);
        let r = 0i32.wrapping_sub(d);
        self.clr(ST_N | ST_Z | ST_V);
        if r > 0 {
            self.set(b, rd, r);
        }
        self.set_nz(r as u32);
        self.put(ST_V, r == i32::MIN);
        self.cyc(1);
    }

    /// Add | Addc | AddiW | AddiL | Addk
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_add(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let a = match kind {
            AddiW => self.param_word(bus) as u32,
            AddiL => self.param_long(bus),
            Addk => fw_inc(k),
            _ => self.r(b, rs) as u32,
        };
        let bb = self.r(b, rd) as u32;
        let mut r = a.wrapping_add(bb);
        if kind == Addc && self.flag(ST_C) {
            r = r.wrapping_add(1);
        }
        self.clr(ST_N | ST_C | ST_Z | ST_V);
        self.set(b, rd, r as i32);
        self.set_nzcv_add(a, bb, r);
        self.cyc(match kind {
            AddiW => 2,
            AddiL => 3,
            _ => 1,
        });
    }

    /// And | Andi | Andn | Or | Ori | Xor | Xori
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_and(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let d = self.r(b, rd) as u32;
        let v = match kind {
            And => d & self.r(b, rs) as u32,
            Andn => d & !(self.r(b, rs) as u32),
            Andi => d & !self.param_long(bus),
            Or => d | self.r(b, rs) as u32,
            Ori => d | self.param_long(bus),
            Xor => d ^ self.r(b, rs) as u32,
            _ => d ^ self.param_long(bus),
        };
        self.clr(ST_Z);
        self.set(b, rd, v as i32);
        self.put(ST_Z, v == 0);
        self.cyc(if matches!(kind, Andi | Ori | Xori) { 3 } else { 1 });
    }

    /// BtstK | BtstR
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_btst_k(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let bit = if kind == BtstK { 31 - k } else { self.r(b, rs) as u32 & 0x1f };
        self.clr(ST_Z);
        let v = !(self.r(b, rd) as u32);
        self.put(ST_Z, (v >> bit) & 1 != 0);
        self.cyc(if kind == BtstK { 1 } else { 2 });
    }

    /// Clrc
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_clrc(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        self.clr(ST_C);
        self.cyc(1);
    }

    /// Setc
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_setc(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        self.st |= ST_C;
        self.cyc(1);
    }

    /// Cmp | CmpiW | CmpiL
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_cmp(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let d = self.r(b, rd) as u32;
        let t = match kind {
            CmpiW => (!(self.param_word(bus)) as i16) as i32 as u32,
            CmpiL => !self.param_long(bus),
            _ => self.r(b, rs) as u32,
        };
        let r = d.wrapping_sub(t);
        self.clr(ST_N | ST_C | ST_Z | ST_V);
        self.set_nzcv_sub(d, t, r);
        self.cyc(match kind {
            CmpiW => 2,
            CmpiL => 3,
            _ => 1,
        });
    }

    /// Dint
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_dint(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        self.st &= !ST_IE;
        self.cyc(3);
    }

    /// Eint
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_eint(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        self.st |= ST_IE;
        self.check_interrupt(bus);
        self.cyc(3);
    }

    /// Divs
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_divs(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let s = self.r(b, rs);
        self.clr(ST_N | ST_Z | ST_V);
        if rd & 1 == 0 {
            if s == 0 {
                self.st |= ST_V;
            } else {
                let d1 = self.r(b, rd);
                let d2 = self.r(b, rd + 1);
                let dividend = ((d1 as u32 as u64) << 32 | d2 as u32 as u64) as i64;
                match (dividend.checked_div(s as i64), dividend.checked_rem(s as i64)) {
                    (Some(q), Some(rem)) if q as i32 as i64 == q => {
                        self.set(b, rd, q as i32);
                        self.set(b, rd + 1, rem as i32);
                        self.set_nz(q as i32 as u32);
                    }
                    _ => self.st |= ST_V,
                }
            }
            self.cyc(40);
        } else {
            if s == 0 {
                self.st |= ST_V;
            } else {
                let v = self.r(b, rd).wrapping_div(s);
                self.set(b, rd, v);
                self.set_nz(v as u32);
            }
            self.cyc(39);
        }
    }

    /// Divu
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_divu(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let s = self.r(b, rs) as u32;
        self.clr(ST_Z | ST_V);
        if rd & 1 == 0 {
            if s == 0 {
                self.st |= ST_V;
            } else {
                let d1 = self.r(b, rd) as u32;
                let d2 = self.r(b, rd + 1) as u32;
                let dividend = (d1 as u64) << 32 | d2 as u64;
                let q = dividend / s as u64;
                let rem = (dividend % s as u64) as u32;
                if q > 0xffff_ffff {
                    self.st |= ST_V;
                } else {
                    self.set(b, rd, q as u32 as i32);
                    self.set(b, rd + 1, rem as i32);
                    self.put(ST_Z, q == 0);
                }
            }
        } else if s == 0 {
            self.st |= ST_V;
        } else {
            let v = self.r(b, rd) as u32 / s;
            self.set(b, rd, v as i32);
            self.put(ST_Z, v == 0);
        }
        self.cyc(37);
    }

    /// Exgf0 | Exgf1
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_exgf0(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let shift = if kind == Exgf1 { 6 } else { 0 };
        let temp = (self.st >> shift) & 0x3f;
        self.st &= !(0x3f << shift);
        self.st |= (self.r(b, rd) as u32 & 0x3f) << shift;
        self.set(b, rd, temp as i32);
        self.cyc(1);
    }

    /// Lmo
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_lmo(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let s = self.r(b, rs) as u32;
        self.clr(ST_Z);
        self.put(ST_Z, s == 0);
        let res = if s != 0 { s.leading_zeros() } else { 0 };
        self.set(b, rd, res as i32);
        self.cyc(1);
    }

    /// Mmfm
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_mmfm(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let mut l = self.param_word(bus) as u16;
        self.cyc(3);
        for i in (0..16).rev() {
            if l & 0x8000 != 0 {
                let a = self.r(b, rd) as u32;
                let v = self.rlong(bus, a);
                self.set(b, i, v as i32);
                let a = self.r(b, rd) as u32;
                self.set(b, rd, a.wrapping_add(0x20) as i32);
                self.cyc(4);
            }
            l <<= 1;
        }
    }

    /// Mmtm
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_mmtm(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let mut l = self.param_word(bus) as u16;
        self.cyc(2);
        for i in 0..16 {
            if l & 0x8000 != 0 {
                let a = (self.r(b, rd) as u32).wrapping_sub(0x20);
                self.set(b, rd, a as i32);
                let v = self.r(b, i) as u32;
                self.wlong(bus, a, v);
                self.cyc(4);
            }
            l <<= 1;
        }
    }

    /// Mods
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_mods(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let s = self.r(b, rs);
        self.clr(ST_N | ST_Z | ST_V);
        if s != 0 {
            let v = self.r(b, rd).wrapping_rem(s);
            self.set(b, rd, v);
            self.set_nz(v as u32);
        } else {
            self.st |= ST_V;
        }
        self.cyc(40);
    }

    /// Modu
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_modu(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let s = self.r(b, rs) as u32;
        self.clr(ST_Z | ST_V);
        if s != 0 {
            let v = self.r(b, rd) as u32 % s;
            self.set(b, rd, v as i32);
            self.put(ST_Z, v == 0);
        } else {
            self.st |= ST_V;
        }
        self.cyc(35);
    }

    /// Mpys
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_mpys(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let m1 = sext(self.r(b, rs) as u32, self.fw(true)) as i32;
        let d = self.r(b, rd);
        self.clr(ST_N | ST_Z);
        let p = (m1 as i64) * (d as i64);
        self.put(ST_Z, p == 0);
        self.put(ST_N, p < 0);
        self.set(b, rd, (p >> 32) as i32);
        self.set(b, rd | 1, p as i32);
        self.cyc(20);
    }

    /// Mpyu
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_mpyu(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let m1 = zext(self.r(b, rs) as u32, self.fw(true));
        let d = self.r(b, rd) as u32;
        self.clr(ST_Z);
        let p = (m1 as u64) * (d as u64);
        self.put(ST_Z, p == 0);
        self.set(b, rd, (p >> 32) as i32);
        self.set(b, rd | 1, p as i32);
        self.cyc(21);
    }

    /// Neg | Negb
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_neg(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let d = self.r(b, rd) as u32;
        let t = if kind == Negb && self.flag(ST_C) { d.wrapping_add(1) } else { d };
        let r = 0u32.wrapping_sub(t);
        self.clr(ST_N | ST_C | ST_Z | ST_V);
        self.set_nzcv_sub(0, t, r);
        self.set(b, rd, r as i32);
        self.cyc(1);
    }

    /// Nop
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_nop(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        self.cyc(1);
    }

    /// Not
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_not(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let v = !(self.r(b, rd) as u32);
        self.clr(ST_Z);
        self.set(b, rd, v as i32);
        self.put(ST_Z, v == 0);
        self.cyc(1);
    }

    /// Setf0 | Setf1
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_setf0(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Setf1;
        let shift = if f { 6 } else { 0 };
        self.st &= !(0x3f << shift);
        self.st |= (op as u32 & 0x3f) << shift;
        self.cyc(1 + f as u64);
    }

    /// Sext0 | Sext1
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_sext0(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let w = self.fw(kind == Sext1);
        let v = sext(self.r(b, rd) as u32, w);
        self.clr(ST_N | ST_Z);
        self.set(b, rd, v as i32);
        self.set_nz(v);
        self.cyc(3);
    }

    /// Zext0 | Zext1
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_zext0(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let w = self.fw(kind == Zext1);
        let v = zext(self.r(b, rd) as u32, w);
        self.clr(ST_Z);
        self.set(b, rd, v as i32);
        self.put(ST_Z, v == 0);
        self.cyc(1);
    }

    /// RlK | RlR
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_rl_k(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let kk = if kind == RlK { k } else { self.r(b, rs) as u32 & 0x1f };
        let d = self.r(b, rd) as u32;
        let mut res = d;
        self.clr(ST_C | ST_Z);
        if kk != 0 {
            res <<= kk - 1;
            self.put(ST_C, res & 0x8000_0000 != 0);
            res <<= 1;
            res |= d >> (kk.wrapping_neg() & 0x1f);
            self.set(b, rd, res as i32);
        }
        self.put(ST_Z, res == 0);
        self.cyc(1);
    }

    /// SlaK | SlaR
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_sla_k(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let kk = if kind == SlaK { k } else { self.r(b, rs) as u32 & 0x1f };
        let mut res = self.r(b, rd) as u32;
        self.clr(ST_N | ST_C | ST_Z | ST_V);
        if kk != 0 {
            let mask = (0xffff_ffffu32 << (31 - kk)) & 0x7fff_ffff;
            let res2 = if res & 0x8000_0000 != 0 { res ^ mask } else { res };
            self.put(ST_V, res2 & mask != 0);
            res <<= kk - 1;
            self.put(ST_C, res & 0x8000_0000 != 0);
            res <<= 1;
            self.set(b, rd, res as i32);
        }
        self.set_nz(res);
        self.cyc(3);
    }

    /// SllK | SllR
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_sll_k(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let kk = if kind == SllK { k } else { self.r(b, rs) as u32 & 0x1f };
        let mut res = self.r(b, rd) as u32;
        self.clr(ST_C | ST_Z);
        if kk != 0 {
            res <<= kk - 1;
            self.put(ST_C, res & 0x8000_0000 != 0);
            res <<= 1;
            self.set(b, rd, res as i32);
        }
        self.put(ST_Z, res == 0);
        self.cyc(1);
    }

    /// SraK | SraR
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_sra_k(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let kk_src = if kind == SraK { k } else { self.r(b, rs) as u32 };
        let kk = kk_src.wrapping_neg() & 0x1f;
        let mut res = self.r(b, rd);
        self.clr(ST_N | ST_C | ST_Z);
        if kk != 0 {
            res >>= kk - 1;
            self.put(ST_C, res & 1 != 0);
            res >>= 1;
            self.set(b, rd, res);
        }
        self.set_nz(res as u32);
        self.cyc(1);
    }

    /// SrlK | SrlR
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_srl_k(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let kk_src = if kind == SrlK { k } else { self.r(b, rs) as u32 };
        let kk = kk_src.wrapping_neg() & 0x1f;
        let mut res = self.r(b, rd) as u32;
        self.clr(ST_C | ST_Z);
        if kk != 0 {
            res >>= kk - 1;
            self.put(ST_C, res & 1 != 0);
            res >>= 1;
            self.set(b, rd, res as i32);
        }
        self.put(ST_Z, res == 0);
        self.cyc(1);
    }

    /// Sub | Subb | SubiW | SubiL | Subk
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_sub(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let d = self.r(b, rd) as u32;
        let t = match kind {
            SubiW => !(self.param_word(bus) as u32),
            SubiL => !self.param_long(bus),
            Subk => fw_inc(k),
            _ => self.r(b, rs) as u32,
        };
        let mut r = d.wrapping_sub(t);
        if kind == Subb && self.flag(ST_C) {
            r = r.wrapping_sub(1);
        }
        self.clr(ST_N | ST_C | ST_Z | ST_V);
        self.set_nzcv_sub(d, t, r);
        self.set(b, rd, r as i32);
        self.cyc(match kind {
            SubiW => 2,
            SubiL => 3,
            _ => 1,
        });
    }

    // ------------------------------------------------------------ moves
    /// MoviW | MoviL
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_movi_w(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let v = if kind == MoviW { self.param_word(bus) as u32 } else { self.param_long(bus) };
        self.clr(ST_N | ST_Z | ST_V);
        self.set(b, rd, v as i32);
        self.set_nz(v);
        self.cyc(if kind == MoviW { 2 } else { 3 });
    }

    /// Movk
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_movk(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        self.set(b, rd, fw_inc(k) as i32);
        self.cyc(1);
    }

    /// MovbRn
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_movb_rn(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let (a, d) = (self.r(b, rd) as u32, self.r(b, rs) as u32);
        self.wbyte(bus, a, d);
        self.cyc(1);
    }

    /// MovbNr
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_movb_nr(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let a = self.r(b, rs) as u32;
        let v = self.rbyte(bus, a) as i8 as i32;
        self.clr(ST_N | ST_Z | ST_V);
        self.set(b, rd, v);
        self.set_nz(v as u32);
        self.cyc(3);
    }

    /// MovbNn
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_movb_nn(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let a = self.r(b, rs) as u32;
        let v = self.rbyte(bus, a) & 0xff;
        let d = self.r(b, rd) as u32;
        self.wbyte(bus, d, v);
        self.cyc(3);
    }

    /// MovbRNo
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_movb_r_no(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let o = self.param_word(bus) as u32;
        let (a, d) = ((self.r(b, rd) as u32).wrapping_add(o), self.r(b, rs) as u32);
        self.wbyte(bus, a, d);
        self.cyc(3);
    }

    /// MovbNoR
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_movb_no_r(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let o = self.param_word(bus) as u32;
        let a = (self.r(b, rs) as u32).wrapping_add(o);
        let v = self.rbyte(bus, a) as i8 as i32;
        self.clr(ST_N | ST_Z | ST_V);
        self.set(b, rd, v);
        self.set_nz(v as u32);
        self.cyc(5);
    }

    /// MovbNoNo
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_movb_no_no(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let o1 = self.param_word(bus) as u32;
        let o2 = self.param_word(bus) as u32;
        let s = (self.r(b, rs) as u32).wrapping_add(o1);
        let v = self.rbyte(bus, s) & 0xff;
        let d = (self.r(b, rd) as u32).wrapping_add(o2);
        self.wbyte(bus, d, v);
        self.cyc(5);
    }

    /// MovbRa
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_movb_ra(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let a = self.param_long(bus);
        let d = self.r(b, rd) as u32;
        self.wbyte(bus, a, d);
        self.cyc(1);
    }

    /// MovbAr
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_movb_ar(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let a = self.param_long(bus);
        let v = self.rbyte(bus, a) as i8 as i32;
        self.clr(ST_N | ST_Z | ST_V);
        self.set(b, rd, v);
        self.set_nz(v as u32);
        self.cyc(5);
    }

    /// MovbAa
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_movb_aa(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let s = self.param_long(bus);
        let v = self.rbyte(bus, s) & 0xff;
        let d = self.param_long(bus);
        self.wbyte(bus, d, v);
        self.cyc(6);
    }

    /// MoveRr | MoveRrX
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move_rr(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        // MoveRrX: source file `b`, destination the other file.
        let (sb, db) = if kind == MoveRrX { (b, !b) } else { (b, b) };
        let v = self.r(sb, rs);
        self.clr(ST_N | ST_Z | ST_V);
        self.set(db, rd, v);
        self.set_nz(v as u32);
        self.cyc(1);
    }

    /// Move0Rn | Move1Rn
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_rn(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1Rn;
        let (a, d) = (self.r(b, rd) as u32, self.r(b, rs) as u32);
        let w = self.fw(f);
        self.wfield(bus, a, d, w);
        self.cyc(1);
    }

    /// Move0RDn | Move1RDn
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_r_dn(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1RDn;
        let w = self.fw(f);
        let a = (self.r(b, rd) as u32).wrapping_sub(fw_inc(w));
        self.set(b, rd, a as i32);
        let d = self.r(b, rs) as u32;
        self.wfield(bus, a, d, w);
        self.cyc(2);
    }

    /// Move0RNi | Move1RNi
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_r_ni(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1RNi;
        let w = self.fw(f);
        let a = self.r(b, rd) as u32;
        let d = self.r(b, rs) as u32;
        self.wfield(bus, a, d, w);
        let a = self.r(b, rd) as u32;
        self.set(b, rd, a.wrapping_add(fw_inc(w)) as i32);
        self.cyc(1);
    }

    /// Move0Nr | Move1Nr
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_nr(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1Nr;
        let a = self.r(b, rs) as u32;
        let fx = self.fwex(f);
        let v = self.rfield(bus, a, fx);
        self.clr(ST_N | ST_Z | ST_V);
        self.set(b, rd, v as i32);
        self.set_nz(v);
        self.cyc(3);
    }

    /// Move0DnR | Move1DnR
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_dn_r(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1DnR;
        let w = self.fw(f);
        self.clr(ST_N | ST_Z | ST_V);
        let a = (self.r(b, rs) as u32).wrapping_sub(fw_inc(w));
        self.set(b, rs, a as i32);
        let fx = self.fwex(f);
        let v = self.rfield(bus, a, fx);
        self.set(b, rd, v as i32);
        self.set_nz(v);
        self.cyc(4);
    }

    /// Move0NiR | Move1NiR
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_ni_r(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1NiR;
        let w = self.fw(f);
        let a = self.r(b, rs) as u32;
        let fx = self.fwex(f);
        let v = self.rfield(bus, a, fx);
        self.clr(ST_N | ST_Z | ST_V);
        let a = self.r(b, rs) as u32;
        self.set(b, rs, a.wrapping_add(fw_inc(w)) as i32);
        self.set(b, rd, v as i32);
        self.set_nz(v);
        self.cyc(3);
    }

    /// Move0Nn | Move1Nn
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_nn(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1Nn;
        let s = self.r(b, rs) as u32;
        let fx = self.fwex(f);
        let v = self.rfield(bus, s, fx);
        let d = self.r(b, rd) as u32;
        let w = self.fw(f);
        self.wfield(bus, d, v, w);
        self.cyc(3);
    }

    /// Move0DnDn | Move1DnDn
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_dn_dn(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1DnDn;
        let w = self.fw(f);
        let s = (self.r(b, rs) as u32).wrapping_sub(fw_inc(w));
        self.set(b, rs, s as i32);
        let fx = self.fwex(f);
        let v = self.rfield(bus, s, fx);
        let d = (self.r(b, rd) as u32).wrapping_sub(fw_inc(w));
        self.set(b, rd, d as i32);
        self.wfield(bus, d, v, w);
        self.cyc(4);
    }

    /// Move0NiNi | Move1NiNi
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_ni_ni(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1NiNi;
        let w = self.fw(f);
        let s = self.r(b, rs) as u32;
        let fx = self.fwex(f);
        let v = self.rfield(bus, s, fx);
        let s = self.r(b, rs) as u32;
        self.set(b, rs, s.wrapping_add(fw_inc(w)) as i32);
        let d = self.r(b, rd) as u32;
        self.wfield(bus, d, v, w);
        let d = self.r(b, rd) as u32;
        self.set(b, rd, d.wrapping_add(fw_inc(w)) as i32);
        self.cyc(4);
    }

    /// Move0RNo | Move1RNo
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_r_no(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1RNo;
        let o = self.param_word(bus) as u32;
        let a = (self.r(b, rd) as u32).wrapping_add(o);
        let d = self.r(b, rs) as u32;
        let w = self.fw(f);
        self.wfield(bus, a, d, w);
        self.cyc(3);
    }

    /// Move0NoR | Move1NoR
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_no_r(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1NoR;
        let o = self.param_word(bus) as u32;
        self.clr(ST_N | ST_Z | ST_V);
        let a = (self.r(b, rs) as u32).wrapping_add(o);
        let fx = self.fwex(f);
        let v = self.rfield(bus, a, fx);
        self.set(b, rd, v as i32);
        self.set_nz(v);
        self.cyc(5);
    }

    /// Move0NoNi | Move1NoNi
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_no_ni(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1NoNi;
        let o = self.param_word(bus) as u32;
        let a = (self.r(b, rs) as u32).wrapping_add(o);
        let fx = self.fwex(f);
        let v = self.rfield(bus, a, fx);
        let d = self.r(b, rd) as u32;
        let w = self.fw(f);
        self.wfield(bus, d, v, w);
        let d = self.r(b, rd) as u32;
        self.set(b, rd, d.wrapping_add(fw_inc(w)) as i32);
        self.cyc(5);
    }

    /// Move0NoNo | Move1NoNo
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_no_no(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1NoNo;
        let o1 = self.param_word(bus) as u32;
        let o2 = self.param_word(bus) as u32;
        let a = (self.r(b, rs) as u32).wrapping_add(o1);
        let fx = self.fwex(f);
        let v = self.rfield(bus, a, fx);
        let d = (self.r(b, rd) as u32).wrapping_add(o2);
        let w = self.fw(f);
        self.wfield(bus, d, v, w);
        self.cyc(5);
    }

    /// Move0Ra | Move1Ra
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_ra(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1Ra;
        let a = self.param_long(bus);
        let d = self.r(b, rd) as u32;
        let w = self.fw(f);
        self.wfield(bus, a, d, w);
        self.cyc(3);
    }

    /// Move0Ar | Move1Ar
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_ar(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1Ar;
        self.clr(ST_N | ST_Z | ST_V);
        let a = self.param_long(bus);
        let fx = self.fwex(f);
        let v = self.rfield(bus, a, fx);
        self.set(b, rd, v as i32);
        self.set_nz(v);
        self.cyc(5);
    }

    /// Move0ANi | Move1ANi
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_a_ni(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1ANi;
        let a = self.param_long(bus);
        let fx = self.fwex(f);
        let v = self.rfield(bus, a, fx);
        let d = self.r(b, rd) as u32;
        let w = self.fw(f);
        self.wfield(bus, d, v, w);
        let d = self.r(b, rd) as u32;
        self.set(b, rd, d.wrapping_add(fw_inc(w)) as i32);
        self.cyc(5);
    }

    /// Move0Aa | Move1Aa
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_move0_aa(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let f = kind == Move1Aa;
        let s = self.param_long(bus);
        let fx = self.fwex(f);
        let v = self.rfield(bus, s, fx);
        let d = self.param_long(bus);
        let w = self.fw(f);
        self.wfield(bus, d, v, w);
        self.cyc(7);
    }

    // -------------------------------------------------- program control
    /// Call
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_call(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let pc = self.pc;
        self.push(bus, pc);
        self.pc = self.r(b, rd) as u32 & !0xf;
        self.cyc(3);
    }

    /// Callr
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_callr(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let pc = self.pc;
        self.push(bus, pc.wrapping_add(0x10));
        let disp = self.param_word_no_inc(bus);
        self.pc = self.pc.wrapping_add(((disp << 4) + 0x10) as u32);
        self.cyc(3);
    }

    /// Calla
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_calla(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let pc = self.pc;
        self.push(bus, pc.wrapping_add(0x20));
        self.pc = self.param_long_no_inc(bus) & !0xf;
        self.cyc(4);
    }

    /// Dsj | Dsjeq | Dsjne
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_dsj(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let run = match kind {
            Dsjeq => self.flag(ST_Z),
            Dsjne => !self.flag(ST_Z),
            _ => true,
        };
        let mut taken = false;
        if run {
            let v = self.r(b, rd).wrapping_sub(1);
            self.set(b, rd, v);
            taken = v != 0;
        }
        if taken {
            let disp = self.param_word_no_inc(bus);
            self.pc = self.pc.wrapping_add(((disp << 4) + 0x10) as u32);
            self.cyc(3);
        } else {
            self.pc = self.pc.wrapping_add(16);
            self.cyc(2);
        }
    }

    /// Dsjs
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_dsjs(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let v = self.r(b, rd).wrapping_sub(1);
        self.set(b, rd, v);
        if v != 0 {
            if op & 0x0400 != 0 {
                self.pc = self.pc.wrapping_sub(k << 4);
            } else {
                self.pc = self.pc.wrapping_add(k << 4);
            }
            self.cyc(2);
        } else {
            self.cyc(3);
        }
    }

    /// Emu
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_emu(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        self.cyc(6);
    }

    /// Exgpc
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_exgpc(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let t = self.r(b, rd) as u32;
        let pc = self.pc;
        self.set(b, rd, pc as i32);
        self.pc = t & !0xf;
        self.cyc(2);
    }

    /// Getpc
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_getpc(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let pc = self.pc;
        self.set(b, rd, pc as i32);
        self.cyc(1);
    }

    /// Getst
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_getst(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let st = self.st;
        self.set(b, rd, st as i32);
        self.cyc(1);
    }

    /// Jump
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_jump(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        self.pc = self.r(b, rd) as u32 & !0xf;
        self.cyc(2);
    }

    /// Popst
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_popst(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let v = self.pop(bus);
        self.set_st(bus, v);
        self.cyc(8);
    }

    /// Pushst
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_pushst(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let st = self.st;
        self.push(bus, st);
        self.cyc(2);
    }

    /// Putst
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_putst(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let v = self.r(b, rd) as u32;
        self.set_st(bus, v);
        self.cyc(3);
    }

    /// Reti
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_reti(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let st = self.pop(bus);
        self.pc = self.pop(bus) & !0xf;
        self.set_st(bus, st);
        self.cyc(11);
    }

    /// Rets
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_rets(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        self.pc = self.pop(bus) & !0xf;
        let offs = (op & 0x1f) as u32;
        if offs != 0 {
            let sp = self.sp().wrapping_add(offs << 4);
            self.set_sp(sp);
        }
        self.cyc(7);
    }

    /// Rev
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_rev(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        self.set(b, rd, 0x0008);
        self.cyc(1);
    }

    /// Trap
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_trap(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let t = (op & 0x1f) as u32;
        if t != 0 {
            let (pc, st) = (self.pc, self.st);
            self.push(bus, pc);
            self.push(bus, st);
        }
        self.set_st(bus, 0x10);
        self.pc = self.rlong(bus, 0xffff_ffe0u32.wrapping_sub(t << 5)) & !0xf;
        self.cyc(16);
    }

    /// Illop
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_illop(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        let (pc, st) = (self.pc, self.st);
        self.push(bus, pc);
        self.push(bus, st);
        self.set_st(bus, 0x10);
        self.pc = self.rlong(bus, 0xffff_fc20);
        self.cyc(16);
    }

    /// Unimpl
    #[inline(always)]
    #[allow(unused_variables)]
    pub fn x_unimpl(&mut self, bus: &mut impl Bus, kind: Op, b: bool, op: u16) {
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        self.cyc(1);
    }
}
