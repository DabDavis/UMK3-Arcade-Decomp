//! TMS34010 interpreter.
//!
//! A port of MAME's TMS34010 core (src/devices/cpu/tms34010, BSD-3-Clause,
//! Alex Pasadyn / Zsolt Vasvari). Behaviour, including the exact sequence of
//! memory accesses that field reads/writes make, follows MAME, because the
//! interpreter is verified instruction by instruction against MAME traces.
//!
//! Addresses are bit addresses. Memory is 16 bits wide: `Bus::read_word` and
//! `Bus::write_word` always get word-aligned addresses.

mod gfx;
mod optable;
mod video;
pub use video::{DisplayParams, Screen};
pub use optable::{Op, OPTABLE};

pub const ST_N: u32 = 1 << 31;
pub const ST_C: u32 = 1 << 30;
pub const ST_Z: u32 = 1 << 29;
pub const ST_V: u32 = 1 << 28;
pub const ST_P: u32 = 1 << 25;
pub const ST_IE: u32 = 1 << 21;
pub const ST_FE1: u32 = 1 << 11;
pub const ST_FE0: u32 = 1 << 5;

/// I/O register indices (C0000000h + 10h * index).
pub mod ioreg {
    pub const HESYNC: usize = 0;
    pub const HEBLNK: usize = 1;
    pub const HSBLNK: usize = 2;
    pub const HTOTAL: usize = 3;
    pub const VESYNC: usize = 4;
    pub const VEBLNK: usize = 5;
    pub const VSBLNK: usize = 6;
    pub const VTOTAL: usize = 7;
    pub const DPYCTL: usize = 8;
    pub const DPYSTRT: usize = 9;
    pub const DPYINT: usize = 10;
    pub const CONTROL: usize = 11;
    pub const HSTDATA: usize = 12;
    pub const HSTADRL: usize = 13;
    pub const HSTADRH: usize = 14;
    pub const HSTCTLL: usize = 15;
    pub const HSTCTLH: usize = 16;
    pub const INTENB: usize = 17;
    pub const INTPEND: usize = 18;
    pub const CONVSP: usize = 19;
    pub const CONVDP: usize = 20;
    pub const PSIZE: usize = 21;
    pub const PMASK: usize = 22;
    pub const DPYTAP: usize = 27;
    pub const HCOUNT: usize = 28;
    pub const VCOUNT: usize = 29;
    pub const DPYADR: usize = 30;
    pub const REFCNT: usize = 31;
}

/// Interrupt bits in INTPEND / INTENB.
pub const INT1: u16 = 0x0002;
pub const INT2: u16 = 0x0004;
pub const HI: u16 = 0x0200;
pub const DI: u16 = 0x0400;
pub const WV: u16 = 0x0800;

const IO_BASE: u32 = 0xC000_0000;
const IO_END: u32 = 0xC000_0200;

/// The system bus. Addresses are word-aligned bit addresses.
pub trait Bus {
    fn read_word(&mut self, addr: u32) -> u16;
    fn write_word(&mut self, addr: u32, data: u16);
    /// VRAM shift-register transfers (DPYCTL SRT bit). Default: unsupported.
    fn to_shiftreg(&mut self, _addr: u32, _shiftreg: &mut [u16]) -> bool {
        false
    }
    fn from_shiftreg(&mut self, _addr: u32, _shiftreg: &[u16]) -> bool {
        false
    }
    /// Extra cycles the machine charges the current instruction (MAME's
    /// adjust_icount from a memory handler). Taken and cleared after each step.
    fn take_stall(&mut self) -> u64 {
        0
    }
}

/// Something the interpreter cannot do yet. The instruction that raised it
/// has not been (fully) executed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    Unimplemented { pc: u32, op: u16, what: &'static str },
}

pub struct Cpu {
    /// A0-A14 = regs[0..15], SP = regs[15], Bn = regs[30 - n].
    pub regs: [i32; 31],
    pub pc: u32,
    /// PC of the instruction being executed.
    pub ppc: u32,
    pub st: u32,
    pub io: [u16; 32],
    /// Cycles executed (MAME's counts).
    pub cycles: u64,
    /// Scanline timing (`set_screen`); without it VCOUNT never changes,
    /// HCOUNT reads 0 and no display interrupt happens.
    video: Option<video::Video>,
    /// Take interrupts automatically when ST/INTENB change (as MAME does
    /// while executing). Off in lockstep comparisons, which inject them.
    pub auto_interrupts: bool,
    /// Set when the current instruction accessed the CPU's I/O registers.
    pub touched_io: bool,
    convsp: u32,
    convdp: u32,
    pixelshift: u32,
    /// Split FILL/PIXBLT into draw and complete steps, like MAME across
    /// timeslices (see gfx.rs). For lockstep comparisons.
    pub gfx_split: bool,
    gfxcycles: u64,
    shiftreg: Vec<u16>,
    fault: Option<Fault>,
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
fn ri(b: bool, n: usize) -> usize {
    if b {
        30 - n
    } else {
        n
    }
}

#[inline]
fn sext(v: u32, width: u32) -> u32 {
    if width == 0 || width >= 32 {
        v
    } else {
        (((v << (32 - width)) as i32) >> (32 - width)) as u32
    }
}

#[inline]
fn zext(v: u32, width: u32) -> u32 {
    if width == 0 || width >= 32 {
        v
    } else {
        v & (0xffff_ffffu32 >> (32 - width))
    }
}

/// fw_inc: field size 0 means 32.
#[inline]
fn fw_inc(k: u32) -> u32 {
    if k == 0 {
        32
    } else {
        k
    }
}

#[inline]
pub(crate) fn x_of(v: i32) -> i16 {
    v as i16
}
#[inline]
pub(crate) fn y_of(v: i32) -> i16 {
    (v >> 16) as i16
}
#[inline]
pub(crate) fn xy(x: i16, y: i16) -> i32 {
    ((y as u16 as u32) << 16 | x as u16 as u32) as i32
}

impl Cpu {
    pub fn new() -> Self {
        Cpu {
            regs: [0; 31],
            pc: 0,
            ppc: 0,
            st: 0,
            io: [0; 32],
            cycles: 0,
            video: None,
            auto_interrupts: true,
            touched_io: false,
            convsp: 0,
            convdp: 0,
            pixelshift: 0,
            gfx_split: false,
            gfxcycles: 0,
            shiftreg: vec![0; 8 * 512],
            fault: None,
        }
    }

    pub fn reset(&mut self, bus: &mut impl Bus) {
        let (auto, split, video) = (self.auto_interrupts, self.gfx_split, self.video.take());
        *self = Cpu::new();
        self.auto_interrupts = auto;
        self.gfx_split = split;
        self.video = video;
        self.pc = self.rlong(bus, 0xffff_ffe0) & 0xffff_fff0;
        self.st = 0x10;
    }

    // ---------------------------------------------------------------- registers

    pub fn a(&self, n: usize) -> u32 {
        self.regs[n] as u32
    }
    pub fn b(&self, n: usize) -> u32 {
        self.regs[30 - n] as u32
    }
    #[inline]
    fn r(&self, b: bool, n: usize) -> i32 {
        self.regs[ri(b, n)]
    }
    #[inline]
    fn set(&mut self, b: bool, n: usize, v: i32) {
        self.regs[ri(b, n)] = v;
    }
    #[inline]
    fn sp(&self) -> u32 {
        self.regs[15] as u32
    }
    #[inline]
    fn set_sp(&mut self, v: u32) {
        self.regs[15] = v as i32;
    }
    #[inline]
    fn breg(&self, n: usize) -> i32 {
        self.regs[30 - n]
    }
    fn fw(&self, f: bool) -> u32 {
        (self.st >> if f { 6 } else { 0 }) & 0x1f
    }
    fn fwex(&self, f: bool) -> u32 {
        (self.st >> if f { 6 } else { 0 }) & 0x3f
    }
    fn offset(&self) -> u32 {
        self.breg(4) as u32
    }
    fn wstart(&self) -> (i16, i16) {
        (x_of(self.breg(5)), y_of(self.breg(5)))
    }
    fn wend(&self) -> (i16, i16) {
        (x_of(self.breg(6)), y_of(self.breg(6)))
    }
    fn window_checking(&self) -> u16 {
        (self.io[ioreg::CONTROL] >> 6) & 3
    }

    // ------------------------------------------------------------------- flags

    #[inline]
    fn flag(&self, bit: u32) -> bool {
        self.st & bit != 0
    }
    #[inline]
    fn put(&mut self, bit: u32, v: bool) {
        if v {
            self.st |= bit;
        }
    }
    #[inline]
    fn clr(&mut self, bits: u32) {
        self.st &= !bits;
    }
    #[inline]
    fn set_nz(&mut self, v: u32) {
        self.put(ST_Z, v == 0);
        self.put(ST_N, v & 0x8000_0000 != 0);
    }
    fn set_nzcv_sub(&mut self, a: u32, b: u32, r: u32) {
        self.set_nz(r);
        self.put(ST_V, ((a ^ b) & (a ^ r)) & 0x8000_0000 != 0);
        self.put(ST_C, b > a);
    }
    fn set_nzcv_add(&mut self, a: u32, b: u32, r: u32) {
        self.set_nz(r);
        self.put(ST_V, (!(a ^ b) & (a ^ r)) & 0x8000_0000 != 0);
        self.put(ST_C, !a < b);
    }

    pub fn set_st(&mut self, bus: &mut impl Bus, st: u32) {
        self.st = st;
        self.check_interrupt(bus);
    }

    // ------------------------------------------------------------------ memory

    fn rdw(&mut self, bus: &mut impl Bus, a: u32) -> u32 {
        let a = a & !15;
        if (IO_BASE..IO_END).contains(&a) {
            self.io_read(((a - IO_BASE) >> 4) as usize) as u32
        } else {
            bus.read_word(a) as u32
        }
    }
    fn wrw(&mut self, bus: &mut impl Bus, a: u32, v: u32) {
        let a = a & !15;
        if (IO_BASE..IO_END).contains(&a) {
            self.io_write(bus, ((a - IO_BASE) >> 4) as usize, v as u16);
        } else {
            bus.write_word(a, v as u16);
        }
    }
    fn rdd(&mut self, bus: &mut impl Bus, a: u32) -> u32 {
        let lo = self.rdw(bus, a);
        lo | self.rdw(bus, a.wrapping_add(16)) << 16
    }
    fn wrd(&mut self, bus: &mut impl Bus, a: u32, v: u32) {
        self.wrw(bus, a, v);
        self.wrw(bus, a.wrapping_add(16), v >> 16);
    }

    /// RFIELDMAC / RFIELDMAC_BIG / RFIELDMAC_32 with field size+extend `fwex`.
    fn rfield(&mut self, bus: &mut impl Bus, addr: u32, fwex: u32) -> u32 {
        let w = fwex & 0x1f;
        let v = match w {
            0 => return self.rlong(bus, addr),
            1..=17 => {
                let mask = (1u32 << w) - 1;
                let max = 17 - w;
                let shift = addr & 15;
                let off = addr & !15;
                if shift >= max {
                    (self.rdd(bus, off) >> shift) & mask
                } else {
                    (self.rdw(bus, off) >> shift) & mask
                }
            }
            _ => {
                let mask = (1u32 << w) - 1;
                let max = 33 - w;
                let shift = addr & 15;
                let off = addr & !15;
                let mut ret = self.rdd(bus, off) >> shift;
                if shift >= max {
                    ret |= self.rdw(bus, off.wrapping_add(0x20)) << (32 - shift);
                }
                ret & mask
            }
        };
        if fwex & 0x20 != 0 {
            sext(v, w)
        } else {
            v
        }
    }

    /// WFIELDMAC / WFIELDMAC_BIG / WFIELDMAC_32 with field size `w`.
    fn wfield(&mut self, bus: &mut impl Bus, addr: u32, data: u32, w: u32) {
        match w {
            0 => self.wlong(bus, addr, data),
            // wfield_16: an aligned word is written as is (no read)
            16 if addr & 15 == 0 => self.wrw(bus, addr, data & 0xffff),
            1..=17 => {
                let mask = (1u32 << w) - 1;
                let max = 17 - w;
                let shift = addr & 15;
                let md = data & mask;
                let off = addr & !15;
                if shift >= max {
                    let old = self.rdd(bus, off) & !(mask << shift);
                    self.wrd(bus, off, (md << shift) | old);
                } else {
                    let old = self.rdw(bus, off) & !(mask << shift);
                    self.wrw(bus, off, (md << shift) | old);
                }
            }
            _ => {
                let mask = (1u32 << w) - 1;
                let max = 33 - w;
                let mut shift = addr & 15;
                let md = data & mask;
                let off = addr & !15;
                let old = self.rdd(bus, off) & !(mask << shift);
                self.wrd(bus, off, (md << shift) | old);
                if shift >= max {
                    shift = 32 - shift;
                    let old = self.rdw(bus, off.wrapping_add(0x20)) & !(mask >> shift);
                    // MAME writes this word back to `off`, not `off + 0x20`.
                    // Kept identical so traces match; flagged for review.
                    self.wrw(bus, off, (md >> shift) | old);
                }
            }
        }
    }

    pub fn rlong(&mut self, bus: &mut impl Bus, a: u32) -> u32 {
        if a & 15 != 0 {
            let shift = a & 15;
            let off = a & !15;
            (self.rdd(bus, off) >> shift) | (self.rdd(bus, off.wrapping_add(0x20)) << (32 - shift))
        } else {
            self.rdd(bus, a)
        }
    }
    fn wlong(&mut self, bus: &mut impl Bus, a: u32, d: u32) {
        if a & 15 != 0 {
            let shift = a & 15;
            let off = a & !15;
            let old = self.rdd(bus, off) & (0xffff_ffff >> (32 - shift));
            let hi = self.rdd(bus, off.wrapping_add(0x20)) & (0xffff_ffff << shift);
            self.wrd(bus, off, (d << shift) | old);
            self.wrd(bus, off.wrapping_add(0x20), (d >> (32 - shift)) | hi);
        } else {
            self.wrd(bus, a, d);
        }
    }
    fn rbyte(&mut self, bus: &mut impl Bus, a: u32) -> u32 {
        self.rfield(bus, a, 8)
    }
    fn wbyte(&mut self, bus: &mut impl Bus, a: u32, d: u32) {
        self.wfield(bus, a, d, 8)
    }
    fn push(&mut self, bus: &mut impl Bus, v: u32) {
        let sp = self.sp().wrapping_sub(0x20);
        self.set_sp(sp);
        self.wlong(bus, sp, v);
    }
    fn pop(&mut self, bus: &mut impl Bus) -> u32 {
        let sp = self.sp();
        let v = self.rlong(bus, sp);
        self.set_sp(sp.wrapping_add(0x20));
        v
    }

    fn fetch(&mut self, bus: &mut impl Bus) -> u16 {
        let pc = self.pc;
        self.pc = pc.wrapping_add(16);
        self.rdw(bus, pc) as u16
    }
    fn param_word(&mut self, bus: &mut impl Bus) -> i32 {
        self.fetch(bus) as i16 as i32
    }
    fn param_long(&mut self, bus: &mut impl Bus) -> u32 {
        let pc = self.pc;
        self.pc = pc.wrapping_add(32);
        let lo = self.rdw(bus, pc);
        lo | self.rdw(bus, pc.wrapping_add(16)) << 16
    }
    fn param_word_no_inc(&mut self, bus: &mut impl Bus) -> i32 {
        let pc = self.pc;
        self.rdw(bus, pc) as u16 as i16 as i32
    }
    fn param_long_no_inc(&mut self, bus: &mut impl Bus) -> u32 {
        let pc = self.pc;
        let lo = self.rdw(bus, pc);
        lo | self.rdw(bus, pc.wrapping_add(16)) << 16
    }

    // ------------------------------------------------------------------ pixels

    fn sxytol(&self, v: i32) -> u32 {
        ((y_of(v) as i32 as u32).wrapping_mul(self.convsp))
            .wrapping_add(((x_of(v) as i32) << self.pixelshift) as u32)
            .wrapping_add(self.offset())
    }
    fn dxytol(&self, v: i32) -> u32 {
        ((y_of(v) as i32 as u32).wrapping_mul(self.convdp))
            .wrapping_add(((x_of(v) as i32) << self.pixelshift) as u32)
            .wrapping_add(self.offset())
    }

    fn raster_op(&self) -> Option<u32> {
        let n = ((self.io[ioreg::CONTROL] >> 10) & 0x1f) as u32;
        if n == 0 || n >= 22 {
            None
        } else {
            Some(n)
        }
    }
    fn apply_rop(&self, n: u32, new: u32, old: u32) -> u32 {
        match n {
            1 => new & old,
            2 => new & !old,
            3 => 0,
            4 => new | !old,
            5 => !(new ^ old),
            6 => !old,
            7 => !(new | old),
            8 => new | old,
            9 => old,
            10 => new ^ old,
            11 => !new & old,
            12 => 0xffff,
            13 => !new | old,
            14 => !(new & old),
            15 => !new,
            16 => new.wrapping_add(old),
            17 => {
                let psize = self.io[ioreg::PSIZE] as u32;
                let max = if psize == 0 { 0xffff_ffff } else { 0xffff_ffffu32 >> (32 - psize.min(32)) };
                let res = new.wrapping_add(old);
                if res > max {
                    max
                } else {
                    res
                }
            }
            18 => old.wrapping_sub(new),
            19 => {
                if old > new {
                    old - new
                } else {
                    0
                }
            }
            20 => {
                if old > new {
                    old
                } else {
                    new
                }
            }
            21 => {
                if old > new {
                    new
                } else {
                    old
                }
            }
            _ => new,
        }
    }
    /// (shift mask, pixel mask) per PSIZE index, as in MAME's RP/WP macros.
    fn pix_masks(&self) -> Option<(u32, u32, usize)> {
        match self.io[ioreg::PSIZE] {
            0x02 => Some((0x0e, 0x03, 1)),
            0x04 => Some((0x0c, 0x0f, 2)),
            0x08 => Some((0x08, 0xff, 3)),
            0x10 => Some((0, 0xffff, 4)),
            0x20 => Some((0, 0xffff_ffff, 5)),
            _ => Some((0x0f, 0x01, 0)),
        }
    }

    fn read_pixel(&mut self, bus: &mut impl Bus, offset: u32) -> u32 {
        if self.io[ioreg::DPYCTL] & 0x0800 != 0 {
            let mut sr = std::mem::take(&mut self.shiftreg);
            if !bus.to_shiftreg(offset, &mut sr) {
                self.fault("shift-register read");
            }
            self.shiftreg = sr;
            return self.shiftreg[0] as u32;
        }
        let (m1, m2, i) = self.pix_masks().unwrap();
        match i {
            4 => self.rdw(bus, offset & 0xffff_fff0),
            5 => self.rdd(bus, offset & 0xffff_ffe0),
            _ => (self.rdw(bus, offset & 0xffff_fff0) >> (offset & m1)) & m2,
        }
    }

    fn write_pixel(&mut self, bus: &mut impl Bus, offset: u32, data: u32) {
        if self.io[ioreg::DPYCTL] & 0x0800 != 0 {
            let sr = std::mem::take(&mut self.shiftreg);
            if !bus.from_shiftreg(offset, &sr) {
                self.fault("shift-register write");
            }
            self.shiftreg = sr;
            return;
        }
        let (m1, m2, i) = self.pix_masks().unwrap();
        let transparent = self.io[ioreg::CONTROL] & 0x20 != 0;
        let rop = self.raster_op();
        match i {
            4 | 5 => {
                let (a, wide) = if i == 4 { (offset & 0xffff_fff0, false) } else { (offset & 0xffff_ffe0, true) };
                let mut data = data;
                if let Some(n) = rop {
                    let old = if wide { self.rdd(bus, a) } else { self.rdw(bus, a) };
                    data = self.apply_rop(n, data, old);
                }
                if transparent && data == 0 {
                    return;
                }
                if wide {
                    self.wrd(bus, a, data)
                } else {
                    self.wrw(bus, a, data)
                }
            }
            _ => {
                let a = offset & 0xffff_fff0;
                let shift = offset & m1;
                match (rop, transparent) {
                    (None, false) => {
                        let pix = self.rdw(bus, a);
                        let d = data & m2;
                        self.wrw(bus, a, (pix & !(m2 << shift)) | (d << shift));
                    }
                    (None, true) => {
                        let d = data & m2;
                        if d != 0 {
                            let pix = self.rdw(bus, a);
                            self.wrw(bus, a, (pix & !(m2 << shift)) | (d << shift));
                        }
                    }
                    (Some(n), t) => {
                        let pix = self.rdw(bus, a);
                        let d = self.apply_rop(n, data & m2, (pix >> shift) & m2) & m2;
                        if !t || d != 0 {
                            self.wrw(bus, a, (pix & !(m2 << shift)) | (d << shift));
                        }
                    }
                }
            }
        }
    }

    // ---------------------------------------------------------- I/O registers

    fn io_read(&mut self, n: usize) -> u16 {
        // Without a screen the timing registers are guesses.
        self.touched_io = self.video.is_none();
        match n {
            ioreg::HCOUNT => self.hcount(),
            ioreg::REFCNT => ((self.cycles / 16) & 0xfffc) as u16,
            ioreg::INTPEND => self.intpend_read(),
            _ => self.io[n],
        }
    }

    fn io_write(&mut self, bus: &mut impl Bus, n: usize, data: u16) {
        self.touched_io = self.video.is_none();
        let old = self.io[n];
        self.io[n] = data;
        match n {
            ioreg::PSIZE => {
                self.pixelshift = match data {
                    0x02 => 1,
                    0x04 => 2,
                    0x08 => 3,
                    0x10 => 4,
                    _ => 0,
                }
            }
            ioreg::HSTCTLH => {
                // HALT (bit 15) and NMI (bit 8) requests are left to the machine.
            }
            ioreg::HSTCTLL => {
                // the TMS34010 can change MSGOUT, set INTOUT and clear INTIN
                let mut new = (old & 0xff8f) | (data & 0x0070);
                new |= data & 0x0080;
                new &= data | !0x0008;
                self.io[n] = new;
                if old & 0x0008 != 0 && new & 0x0008 == 0 {
                    self.io[ioreg::INTPEND] &= !HI;
                }
            }
            ioreg::CONVSP => self.convsp = 1u32 << (!data & 0x1f),
            ioreg::CONVDP => self.convdp = 1u32 << (!data & 0x1f),
            ioreg::INTENB => {
                self.check_interrupt(bus);
            }
            ioreg::INTPEND => {
                // X1P, X2P and HIP are read-only; WVP and DIP can only be cleared
                self.io[n] = old;
                if data & WV == 0 {
                    self.io[n] &= !WV;
                }
                if data & DI == 0 {
                    self.io[n] &= !DI;
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------- interrupts

    /// MAME's check_interrupt(): take the highest pending, enabled interrupt.
    pub fn check_interrupt(&mut self, bus: &mut impl Bus) -> bool {
        if !self.auto_interrupts {
            return false;
        }
        if let Some(v) = self.pending_vector() {
            self.take_interrupt(bus, v);
            return true;
        }
        false
    }

    /// The vector address of the interrupt MAME would take now, if any.
    pub fn pending_vector(&self) -> Option<u32> {
        if self.io[ioreg::HSTCTLH] & 0x0100 != 0 {
            return Some(0xffff_fee0);
        }
        let irq = self.io[ioreg::INTPEND] & self.io[ioreg::INTENB];
        if self.st & ST_IE == 0 || irq == 0 {
            return None;
        }
        if irq & HI != 0 {
            Some(0xffff_fec0)
        } else if irq & DI != 0 {
            Some(0xffff_fea0)
        } else if irq & WV != 0 {
            Some(0xffff_fe80)
        } else if irq & INT1 != 0 {
            Some(0xffff_ffc0)
        } else if irq & INT2 != 0 {
            Some(0xffff_ffa0)
        } else {
            None
        }
    }

    /// Drive external interrupt pin INT1 (MAME execute_set_input_line 0):
    /// sets or clears X1P. Interrupts are taken at the next check_interrupt.
    pub fn set_int1(&mut self, on: bool) {
        if on {
            self.io[ioreg::INTPEND] |= INT1;
        } else {
            self.io[ioreg::INTPEND] &= !INT1;
        }
    }

    /// Push PC and ST, reset ST and jump through `vector`.
    pub fn take_interrupt(&mut self, bus: &mut impl Bus, vector: u32) {
        if vector == 0xffff_fee0 {
            self.io[ioreg::HSTCTLH] &= !0x0100;
            if self.io[ioreg::HSTCTLH] & 0x0200 == 0 {
                let (pc, st) = (self.pc, self.st);
                self.push(bus, pc);
                self.push(bus, st);
            }
        } else {
            let (pc, st) = (self.pc, self.st);
            self.push(bus, pc);
            self.push(bus, st);
        }
        self.st = 0x10;
        self.pc = self.rlong(bus, vector);
        self.cycles += 16;
    }

    fn fault(&mut self, what: &'static str) {
        if self.fault.is_none() {
            self.fault = Some(Fault::Unimplemented { pc: self.ppc, op: 0, what });
        }
    }

    // -------------------------------------------------------------- execution

    /// Execute one instruction.
    pub fn step(&mut self, bus: &mut impl Bus) -> Result<(), Fault> {
        self.touched_io = false;
        self.ppc = self.pc;
        let op = self.fetch(bus);
        self.execute(bus, op);
        self.cycles += bus.take_stall();
        match self.fault.take() {
            Some(Fault::Unimplemented { pc, what, .. }) => Err(Fault::Unimplemented { pc, op, what }),
            None => Ok(()),
        }
    }

    fn cyc(&mut self, n: u64) {
        self.cycles += n;
    }

    fn execute(&mut self, bus: &mut impl Bus, op: u16) {
        let (kind, b) = OPTABLE[(op >> 4) as usize];
        let rs = ((op >> 5) & 0x0f) as usize;
        let rd = (op & 0x0f) as usize;
        let k = ((op >> 5) & 0x1f) as u32;
        use Op::*;
        match kind {
            // ---------------------------------------------------- X/Y operations
            AddXy => {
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
            SubXy => {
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
            CmpXy => {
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
            Cpw => {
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
            Cvxyl => {
                let v = self.dxytol(self.r(b, rs));
                self.set(b, rd, v as i32);
                self.cyc(3);
            }
            Movx => {
                let v = (self.r(b, rd) as u32 & 0xffff_0000) | (self.r(b, rs) as u32 & 0xffff);
                self.set(b, rd, v as i32);
                self.cyc(1);
            }
            Movy => {
                let v = (self.r(b, rs) as u32 & 0xffff_0000) | (self.r(b, rd) as u32 & 0xffff);
                self.set(b, rd, v as i32);
                self.cyc(1);
            }

            // ------------------------------------------------- pixel transfers
            PixtRi => {
                let (a, d) = (self.r(b, rd) as u32, self.r(b, rs) as u32);
                self.write_pixel(bus, a, d);
                self.cyc(2);
            }
            PixtRixy => {
                let dv = self.r(b, rd);
                if self.window_allows(dv) {
                    let a = self.dxytol(dv);
                    let d = self.r(b, rs) as u32;
                    self.write_pixel(bus, a, d);
                }
                self.cyc(4);
            }
            PixtIr => {
                let a = self.r(b, rs) as u32;
                let t = self.read_pixel(bus, a);
                self.clr(ST_V);
                self.set(b, rd, t as i32);
                self.put(ST_V, t != 0);
                self.cyc(4);
            }
            PixtIi => {
                let a = self.r(b, rs) as u32;
                let p = self.read_pixel(bus, a);
                let d = self.r(b, rd) as u32;
                self.write_pixel(bus, d, p);
                self.cyc(4);
            }
            PixtIxyr => {
                let a = self.sxytol(self.r(b, rs));
                let t = self.read_pixel(bus, a);
                self.clr(ST_V);
                self.set(b, rd, t as i32);
                self.put(ST_V, t != 0);
                self.cyc(6);
            }
            PixtIxyixy => {
                let dv = self.r(b, rd);
                if self.window_allows(dv) {
                    let a = self.dxytol(dv);
                    let s = self.sxytol(self.r(b, rs));
                    let p = self.read_pixel(bus, s);
                    self.write_pixel(bus, a, p);
                }
                self.cyc(7);
            }
            Drav => {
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
            FillL | FillXy | Line | PixbltBL | PixbltBXy | PixbltLL | PixbltLXy | PixbltXyL | PixbltXyXy => {
                self.gfx_op(bus, kind, op);
            }

            // ------------------------------------------------------ arithmetic
            Abs => {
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
            Add | Addc | AddiW | AddiL | Addk => {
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
            And | Andi | Andn | Or | Ori | Xor | Xori => {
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
            BtstK | BtstR => {
                let bit = if kind == BtstK { 31 - k } else { self.r(b, rs) as u32 & 0x1f };
                self.clr(ST_Z);
                let v = !(self.r(b, rd) as u32);
                self.put(ST_Z, (v >> bit) & 1 != 0);
                self.cyc(if kind == BtstK { 1 } else { 2 });
            }
            Clrc => {
                self.clr(ST_C);
                self.cyc(1);
            }
            Setc => {
                self.st |= ST_C;
                self.cyc(1);
            }
            Cmp | CmpiW | CmpiL => {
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
            Dint => {
                self.st &= !ST_IE;
                self.cyc(3);
            }
            Eint => {
                self.st |= ST_IE;
                self.check_interrupt(bus);
                self.cyc(3);
            }
            Divs => {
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
            Divu => {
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
            Exgf0 | Exgf1 => {
                let shift = if kind == Exgf1 { 6 } else { 0 };
                let temp = (self.st >> shift) & 0x3f;
                self.st &= !(0x3f << shift);
                self.st |= (self.r(b, rd) as u32 & 0x3f) << shift;
                self.set(b, rd, temp as i32);
                self.cyc(1);
            }
            Lmo => {
                let s = self.r(b, rs) as u32;
                self.clr(ST_Z);
                self.put(ST_Z, s == 0);
                let res = if s != 0 { s.leading_zeros() } else { 0 };
                self.set(b, rd, res as i32);
                self.cyc(1);
            }
            Mmfm => {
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
            Mmtm => {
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
            Mods => {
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
            Modu => {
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
            Mpys => {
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
            Mpyu => {
                let m1 = zext(self.r(b, rs) as u32, self.fw(true));
                let d = self.r(b, rd) as u32;
                self.clr(ST_Z);
                let p = (m1 as u64) * (d as u64);
                self.put(ST_Z, p == 0);
                self.set(b, rd, (p >> 32) as i32);
                self.set(b, rd | 1, p as i32);
                self.cyc(21);
            }
            Neg | Negb => {
                let d = self.r(b, rd) as u32;
                let t = if kind == Negb && self.flag(ST_C) { d.wrapping_add(1) } else { d };
                let r = 0u32.wrapping_sub(t);
                self.clr(ST_N | ST_C | ST_Z | ST_V);
                self.set_nzcv_sub(0, t, r);
                self.set(b, rd, r as i32);
                self.cyc(1);
            }
            Nop => self.cyc(1),
            Not => {
                let v = !(self.r(b, rd) as u32);
                self.clr(ST_Z);
                self.set(b, rd, v as i32);
                self.put(ST_Z, v == 0);
                self.cyc(1);
            }
            Setf0 | Setf1 => {
                let f = kind == Setf1;
                let shift = if f { 6 } else { 0 };
                self.st &= !(0x3f << shift);
                self.st |= (op as u32 & 0x3f) << shift;
                self.cyc(1 + f as u64);
            }
            Sext0 | Sext1 => {
                let w = self.fw(kind == Sext1);
                let v = sext(self.r(b, rd) as u32, w);
                self.clr(ST_N | ST_Z);
                self.set(b, rd, v as i32);
                self.set_nz(v);
                self.cyc(3);
            }
            Zext0 | Zext1 => {
                let w = self.fw(kind == Zext1);
                let v = zext(self.r(b, rd) as u32, w);
                self.clr(ST_Z);
                self.set(b, rd, v as i32);
                self.put(ST_Z, v == 0);
                self.cyc(1);
            }
            RlK | RlR => {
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
            SlaK | SlaR => {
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
            SllK | SllR => {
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
            SraK | SraR => {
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
            SrlK | SrlR => {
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
            Sub | Subb | SubiW | SubiL | Subk => {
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
            MoviW | MoviL => {
                let v = if kind == MoviW { self.param_word(bus) as u32 } else { self.param_long(bus) };
                self.clr(ST_N | ST_Z | ST_V);
                self.set(b, rd, v as i32);
                self.set_nz(v);
                self.cyc(if kind == MoviW { 2 } else { 3 });
            }
            Movk => {
                self.set(b, rd, fw_inc(k) as i32);
                self.cyc(1);
            }
            MovbRn => {
                let (a, d) = (self.r(b, rd) as u32, self.r(b, rs) as u32);
                self.wbyte(bus, a, d);
                self.cyc(1);
            }
            MovbNr => {
                let a = self.r(b, rs) as u32;
                let v = self.rbyte(bus, a) as i8 as i32;
                self.clr(ST_N | ST_Z | ST_V);
                self.set(b, rd, v);
                self.set_nz(v as u32);
                self.cyc(3);
            }
            MovbNn => {
                let a = self.r(b, rs) as u32;
                let v = self.rbyte(bus, a) & 0xff;
                let d = self.r(b, rd) as u32;
                self.wbyte(bus, d, v);
                self.cyc(3);
            }
            MovbRNo => {
                let o = self.param_word(bus) as u32;
                let (a, d) = ((self.r(b, rd) as u32).wrapping_add(o), self.r(b, rs) as u32);
                self.wbyte(bus, a, d);
                self.cyc(3);
            }
            MovbNoR => {
                let o = self.param_word(bus) as u32;
                let a = (self.r(b, rs) as u32).wrapping_add(o);
                let v = self.rbyte(bus, a) as i8 as i32;
                self.clr(ST_N | ST_Z | ST_V);
                self.set(b, rd, v);
                self.set_nz(v as u32);
                self.cyc(5);
            }
            MovbNoNo => {
                let o1 = self.param_word(bus) as u32;
                let o2 = self.param_word(bus) as u32;
                let s = (self.r(b, rs) as u32).wrapping_add(o1);
                let v = self.rbyte(bus, s) & 0xff;
                let d = (self.r(b, rd) as u32).wrapping_add(o2);
                self.wbyte(bus, d, v);
                self.cyc(5);
            }
            MovbRa => {
                let a = self.param_long(bus);
                let d = self.r(b, rd) as u32;
                self.wbyte(bus, a, d);
                self.cyc(1);
            }
            MovbAr => {
                let a = self.param_long(bus);
                let v = self.rbyte(bus, a) as i8 as i32;
                self.clr(ST_N | ST_Z | ST_V);
                self.set(b, rd, v);
                self.set_nz(v as u32);
                self.cyc(5);
            }
            MovbAa => {
                let s = self.param_long(bus);
                let v = self.rbyte(bus, s) & 0xff;
                let d = self.param_long(bus);
                self.wbyte(bus, d, v);
                self.cyc(6);
            }
            MoveRr | MoveRrX => {
                // MoveRrX: source file `b`, destination the other file.
                let (sb, db) = if kind == MoveRrX { (b, !b) } else { (b, b) };
                let v = self.r(sb, rs);
                self.clr(ST_N | ST_Z | ST_V);
                self.set(db, rd, v);
                self.set_nz(v as u32);
                self.cyc(1);
            }
            Move0Rn | Move1Rn => {
                let f = kind == Move1Rn;
                let (a, d) = (self.r(b, rd) as u32, self.r(b, rs) as u32);
                let w = self.fw(f);
                self.wfield(bus, a, d, w);
                self.cyc(1);
            }
            Move0RDn | Move1RDn => {
                let f = kind == Move1RDn;
                let w = self.fw(f);
                let a = (self.r(b, rd) as u32).wrapping_sub(fw_inc(w));
                self.set(b, rd, a as i32);
                let d = self.r(b, rs) as u32;
                self.wfield(bus, a, d, w);
                self.cyc(2);
            }
            Move0RNi | Move1RNi => {
                let f = kind == Move1RNi;
                let w = self.fw(f);
                let a = self.r(b, rd) as u32;
                let d = self.r(b, rs) as u32;
                self.wfield(bus, a, d, w);
                let a = self.r(b, rd) as u32;
                self.set(b, rd, a.wrapping_add(fw_inc(w)) as i32);
                self.cyc(1);
            }
            Move0Nr | Move1Nr => {
                let f = kind == Move1Nr;
                let a = self.r(b, rs) as u32;
                let fx = self.fwex(f);
                let v = self.rfield(bus, a, fx);
                self.clr(ST_N | ST_Z | ST_V);
                self.set(b, rd, v as i32);
                self.set_nz(v);
                self.cyc(3);
            }
            Move0DnR | Move1DnR => {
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
            Move0NiR | Move1NiR => {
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
            Move0Nn | Move1Nn => {
                let f = kind == Move1Nn;
                let s = self.r(b, rs) as u32;
                let fx = self.fwex(f);
                let v = self.rfield(bus, s, fx);
                let d = self.r(b, rd) as u32;
                let w = self.fw(f);
                self.wfield(bus, d, v, w);
                self.cyc(3);
            }
            Move0DnDn | Move1DnDn => {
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
            Move0NiNi | Move1NiNi => {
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
            Move0RNo | Move1RNo => {
                let f = kind == Move1RNo;
                let o = self.param_word(bus) as u32;
                let a = (self.r(b, rd) as u32).wrapping_add(o);
                let d = self.r(b, rs) as u32;
                let w = self.fw(f);
                self.wfield(bus, a, d, w);
                self.cyc(3);
            }
            Move0NoR | Move1NoR => {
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
            Move0NoNi | Move1NoNi => {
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
            Move0NoNo | Move1NoNo => {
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
            Move0Ra | Move1Ra => {
                let f = kind == Move1Ra;
                let a = self.param_long(bus);
                let d = self.r(b, rd) as u32;
                let w = self.fw(f);
                self.wfield(bus, a, d, w);
                self.cyc(3);
            }
            Move0Ar | Move1Ar => {
                let f = kind == Move1Ar;
                self.clr(ST_N | ST_Z | ST_V);
                let a = self.param_long(bus);
                let fx = self.fwex(f);
                let v = self.rfield(bus, a, fx);
                self.set(b, rd, v as i32);
                self.set_nz(v);
                self.cyc(5);
            }
            Move0ANi | Move1ANi => {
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
            Move0Aa | Move1Aa => {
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
            Call => {
                let pc = self.pc;
                self.push(bus, pc);
                self.pc = self.r(b, rd) as u32 & !0xf;
                self.cyc(3);
            }
            Callr => {
                let pc = self.pc;
                self.push(bus, pc.wrapping_add(0x10));
                let disp = self.param_word_no_inc(bus);
                self.pc = self.pc.wrapping_add(((disp << 4) + 0x10) as u32);
                self.cyc(3);
            }
            Calla => {
                let pc = self.pc;
                self.push(bus, pc.wrapping_add(0x20));
                self.pc = self.param_long_no_inc(bus) & !0xf;
                self.cyc(4);
            }
            Dsj | Dsjeq | Dsjne => {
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
            Dsjs => {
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
            Emu => self.cyc(6),
            Exgpc => {
                let t = self.r(b, rd) as u32;
                let pc = self.pc;
                self.set(b, rd, pc as i32);
                self.pc = t & !0xf;
                self.cyc(2);
            }
            Getpc => {
                let pc = self.pc;
                self.set(b, rd, pc as i32);
                self.cyc(1);
            }
            Getst => {
                let st = self.st;
                self.set(b, rd, st as i32);
                self.cyc(1);
            }
            Jump => {
                self.pc = self.r(b, rd) as u32 & !0xf;
                self.cyc(2);
            }
            Popst => {
                let v = self.pop(bus);
                self.set_st(bus, v);
                self.cyc(8);
            }
            Pushst => {
                let st = self.st;
                self.push(bus, st);
                self.cyc(2);
            }
            Putst => {
                let v = self.r(b, rd) as u32;
                self.set_st(bus, v);
                self.cyc(3);
            }
            Reti => {
                let st = self.pop(bus);
                self.pc = self.pop(bus) & !0xf;
                self.set_st(bus, st);
                self.cyc(11);
            }
            Rets => {
                self.pc = self.pop(bus) & !0xf;
                let offs = (op & 0x1f) as u32;
                if offs != 0 {
                    let sp = self.sp().wrapping_add(offs << 4);
                    self.set_sp(sp);
                }
                self.cyc(7);
            }
            Rev => {
                self.set(b, rd, 0x0008);
                self.cyc(1);
            }
            Trap => {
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
            Illop => {
                let (pc, st) = (self.pc, self.st);
                self.push(bus, pc);
                self.push(bus, st);
                self.set_st(bus, 0x10);
                self.pc = self.rlong(bus, 0xffff_fc20);
                self.cyc(16);
            }
            Unimpl => self.cyc(1),

            _ => self.jump(bus, kind, op),
        }
    }

    fn window_allows(&mut self, dv: i32) -> bool {
        let wc = self.window_checking();
        if wc != 0 {
            self.clr(ST_V);
            let (x, y) = (x_of(dv), y_of(dv));
            let (wsx, wsy) = self.wstart();
            let (wex, wey) = self.wend();
            if x < wsx || x > wex || y < wsy || y > wey {
                self.st |= ST_V;
                return false;
            }
            if wc == 1 {
                return false;
            }
        }
        true
    }

    fn jump(&mut self, bus: &mut impl Bus, kind: Op, op: u16) {
        use Op::*;
        let (n, c, z, v) = (self.flag(ST_N), self.flag(ST_C), self.flag(ST_Z), self.flag(ST_V));
        let take = match kind {
            JUc0 | JUc8 | JUcX => true,
            JP0 | JP8 | JPX => !n && !z,
            JLs0 | JLs8 | JLsX => c || z,
            JHi0 | JHi8 | JHiX => !c && !z,
            JLt0 | JLt8 | JLtX => n != v,
            JGe0 | JGe8 | JGeX => n == v,
            JLe0 | JLe8 | JLeX => n != v || z,
            JGt0 | JGt8 | JGtX => n == v && !z,
            JC0 | JC8 | JCX => c,
            JNc0 | JNc8 | JNcX => !c,
            JEq0 | JEq8 | JEqX => z,
            JNe0 | JNe8 | JNeX => !z,
            JV0 | JV8 | JVX => v,
            JNv0 | JNv8 | JNvX => !v,
            JN0 | JN8 | JNX => n,
            JNn0 | JNn8 | JNnX => !n,
            _ => unreachable!("unhandled op {kind:?}"),
        };
        // j_xx_0: 16-bit relative, j_xx_8: 32-bit absolute, j_xx_x: 8-bit relative
        let mode = match kind {
            JUc0 | JP0 | JLs0 | JHi0 | JLt0 | JGe0 | JLe0 | JGt0 | JC0 | JNc0 | JEq0 | JNe0 | JV0 | JNv0 | JN0
            | JNn0 => 0,
            JUc8 | JP8 | JLs8 | JHi8 | JLt8 | JGe8 | JLe8 | JGt8 | JC8 | JNc8 | JEq8 | JNe8 | JV8 | JNv8 | JN8
            | JNn8 => 8,
            _ => 1,
        };
        let rel8 = (op as i8 as i32) << 4;
        let low = op & 0x0f != 0;
        match mode {
            1 => {
                // j_xx_x: 8-bit relative
                if take {
                    self.pc = self.pc.wrapping_add(rel8 as u32);
                    self.cyc(2);
                } else {
                    self.cyc(1);
                }
            }
            8 => {
                if low {
                    if take {
                        self.pc = self.pc.wrapping_add(rel8 as u32);
                        self.cyc(2);
                    } else {
                        self.cyc(1);
                    }
                } else if take {
                    self.pc = self.param_long_no_inc(bus) & !0xf;
                    self.cyc(3);
                } else {
                    self.pc = self.pc.wrapping_add(32);
                    self.cyc(4);
                }
            }
            _ => {
                if low {
                    if take {
                        self.pc = self.pc.wrapping_add(rel8 as u32);
                        self.cyc(2);
                    } else {
                        self.cyc(1);
                    }
                } else if take {
                    let disp = self.param_word_no_inc(bus);
                    self.pc = self.pc.wrapping_add(((disp << 4) + 0x10) as u32);
                    self.cyc(3);
                } else {
                    self.pc = self.pc.wrapping_add(16);
                    self.cyc(2);
                }
            }
        }
    }
}
