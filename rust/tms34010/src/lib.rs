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
mod ops;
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
    /// Set by every write to an I/O register (cleared by whoever watches:
    /// the recompiler's blocks end after one).
    pub io_written: bool,
    /// When set, every I/O register read as (io_tag, register, value)
    /// (umk3 natcheck).
    /// I/O register accesses (tag, register, value); writes have bit 7 of
    /// the register set.
    pub io_log: Option<Vec<(u8, u8, u16)>>,
    pub io_tag: u8,
    /// Interrupts taken (umk3 natcheck).
    pub interrupts: u64,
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
            io_written: false,
            io_log: None,
            io_tag: 0,
            interrupts: 0,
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

    pub fn io_read(&mut self, n: usize) -> u16 {
        // Without a screen the timing registers are guesses.
        self.touched_io = self.video.is_none();
        let v = match n {
            ioreg::HCOUNT => self.hcount(),
            ioreg::REFCNT => ((self.cycles / 16) & 0xfffc) as u16,
            ioreg::INTPEND => self.intpend_read(),
            _ => self.io[n],
        };
        if let Some(l) = self.io_log.as_mut() {
            l.push((self.io_tag, n as u8, v));
        }
        v
    }

    fn io_write(&mut self, bus: &mut impl Bus, n: usize, data: u16) {
        self.touched_io = self.video.is_none();
        if let Some(l) = self.io_log.as_mut() {
            // writes are logged with bit 7 of the register number set
            l.push((self.io_tag, n as u8 | 0x80, data));
        }
        self.io_written = true;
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
        self.interrupts += 1;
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

    /// The `x_*` method that executes opcode kind `kind` (as `execute`
    /// dispatches), for generated code.
    pub fn method_name(kind: Op) -> &'static str {
        use Op::*;
        match kind {
            AddXy => "x_add_xy",
            SubXy => "x_sub_xy",
            CmpXy => "x_cmp_xy",
            Cpw => "x_cpw",
            Cvxyl => "x_cvxyl",
            Movx => "x_movx",
            Movy => "x_movy",
            PixtRi => "x_pixt_ri",
            PixtRixy => "x_pixt_rixy",
            PixtIr => "x_pixt_ir",
            PixtIi => "x_pixt_ii",
            PixtIxyr => "x_pixt_ixyr",
            PixtIxyixy => "x_pixt_ixyixy",
            Drav => "x_drav",
            FillL | FillXy | Line | PixbltBL | PixbltBXy | PixbltLL | PixbltLXy | PixbltXyL | PixbltXyXy => "x_fill_l",
            Abs => "x_abs",
            Add | Addc | AddiW | AddiL | Addk => "x_add",
            And | Andi | Andn | Or | Ori | Xor | Xori => "x_and",
            BtstK | BtstR => "x_btst_k",
            Clrc => "x_clrc",
            Setc => "x_setc",
            Cmp | CmpiW | CmpiL => "x_cmp",
            Dint => "x_dint",
            Eint => "x_eint",
            Divs => "x_divs",
            Divu => "x_divu",
            Exgf0 | Exgf1 => "x_exgf0",
            Lmo => "x_lmo",
            Mmfm => "x_mmfm",
            Mmtm => "x_mmtm",
            Mods => "x_mods",
            Modu => "x_modu",
            Mpys => "x_mpys",
            Mpyu => "x_mpyu",
            Neg | Negb => "x_neg",
            Nop => "x_nop",
            Not => "x_not",
            Setf0 | Setf1 => "x_setf0",
            Sext0 | Sext1 => "x_sext0",
            Zext0 | Zext1 => "x_zext0",
            RlK | RlR => "x_rl_k",
            SlaK | SlaR => "x_sla_k",
            SllK | SllR => "x_sll_k",
            SraK | SraR => "x_sra_k",
            SrlK | SrlR => "x_srl_k",
            Sub | Subb | SubiW | SubiL | Subk => "x_sub",
            MoviW | MoviL => "x_movi_w",
            Movk => "x_movk",
            MovbRn => "x_movb_rn",
            MovbNr => "x_movb_nr",
            MovbNn => "x_movb_nn",
            MovbRNo => "x_movb_r_no",
            MovbNoR => "x_movb_no_r",
            MovbNoNo => "x_movb_no_no",
            MovbRa => "x_movb_ra",
            MovbAr => "x_movb_ar",
            MovbAa => "x_movb_aa",
            MoveRr | MoveRrX => "x_move_rr",
            Move0Rn | Move1Rn => "x_move0_rn",
            Move0RDn | Move1RDn => "x_move0_r_dn",
            Move0RNi | Move1RNi => "x_move0_r_ni",
            Move0Nr | Move1Nr => "x_move0_nr",
            Move0DnR | Move1DnR => "x_move0_dn_r",
            Move0NiR | Move1NiR => "x_move0_ni_r",
            Move0Nn | Move1Nn => "x_move0_nn",
            Move0DnDn | Move1DnDn => "x_move0_dn_dn",
            Move0NiNi | Move1NiNi => "x_move0_ni_ni",
            Move0RNo | Move1RNo => "x_move0_r_no",
            Move0NoR | Move1NoR => "x_move0_no_r",
            Move0NoNi | Move1NoNi => "x_move0_no_ni",
            Move0NoNo | Move1NoNo => "x_move0_no_no",
            Move0Ra | Move1Ra => "x_move0_ra",
            Move0Ar | Move1Ar => "x_move0_ar",
            Move0ANi | Move1ANi => "x_move0_a_ni",
            Move0Aa | Move1Aa => "x_move0_aa",
            Call => "x_call",
            Callr => "x_callr",
            Calla => "x_calla",
            Dsj | Dsjeq | Dsjne => "x_dsj",
            Dsjs => "x_dsjs",
            Emu => "x_emu",
            Exgpc => "x_exgpc",
            Getpc => "x_getpc",
            Getst => "x_getst",
            Jump => "x_jump",
            Popst => "x_popst",
            Pushst => "x_pushst",
            Putst => "x_putst",
            Reti => "x_reti",
            Rets => "x_rets",
            Rev => "x_rev",
            Trap => "x_trap",
            Illop => "x_illop",
            Unimpl => "x_unimpl",
            _ => "x_jcc",
        }
    }

    /// The opcode kind and register-file bit (B) of instruction word `op`.
    pub fn decode(op: u16) -> (Op, bool) {
        OPTABLE[(op >> 4) as usize]
    }

    /// A fault the last instructions raised (as `step` returns them).
    pub fn has_fault(&self) -> bool {
        self.fault.is_some()
    }

    pub fn take_fault(&mut self) -> Option<Fault> {
        self.fault.take()
    }

    /// CPU cycle count at which the next scanline callback is due.
    pub fn next_video_cycle(&self) -> u64 {
        self.video.as_ref().map_or(u64::MAX, |v| v.next_cycle)
    }
    fn execute(&mut self, bus: &mut impl Bus, op: u16) {
        let (kind, b) = OPTABLE[(op >> 4) as usize];
        use Op::*;
        match kind {
            AddXy => self.x_add_xy(bus, kind, b, op),
            SubXy => self.x_sub_xy(bus, kind, b, op),
            CmpXy => self.x_cmp_xy(bus, kind, b, op),
            Cpw => self.x_cpw(bus, kind, b, op),
            Cvxyl => self.x_cvxyl(bus, kind, b, op),
            Movx => self.x_movx(bus, kind, b, op),
            Movy => self.x_movy(bus, kind, b, op),
            PixtRi => self.x_pixt_ri(bus, kind, b, op),
            PixtRixy => self.x_pixt_rixy(bus, kind, b, op),
            PixtIr => self.x_pixt_ir(bus, kind, b, op),
            PixtIi => self.x_pixt_ii(bus, kind, b, op),
            PixtIxyr => self.x_pixt_ixyr(bus, kind, b, op),
            PixtIxyixy => self.x_pixt_ixyixy(bus, kind, b, op),
            Drav => self.x_drav(bus, kind, b, op),
            FillL | FillXy | Line | PixbltBL | PixbltBXy | PixbltLL | PixbltLXy | PixbltXyL | PixbltXyXy => self.x_fill_l(bus, kind, b, op),
            Abs => self.x_abs(bus, kind, b, op),
            Add | Addc | AddiW | AddiL | Addk => self.x_add(bus, kind, b, op),
            And | Andi | Andn | Or | Ori | Xor | Xori => self.x_and(bus, kind, b, op),
            BtstK | BtstR => self.x_btst_k(bus, kind, b, op),
            Clrc => self.x_clrc(bus, kind, b, op),
            Setc => self.x_setc(bus, kind, b, op),
            Cmp | CmpiW | CmpiL => self.x_cmp(bus, kind, b, op),
            Dint => self.x_dint(bus, kind, b, op),
            Eint => self.x_eint(bus, kind, b, op),
            Divs => self.x_divs(bus, kind, b, op),
            Divu => self.x_divu(bus, kind, b, op),
            Exgf0 | Exgf1 => self.x_exgf0(bus, kind, b, op),
            Lmo => self.x_lmo(bus, kind, b, op),
            Mmfm => self.x_mmfm(bus, kind, b, op),
            Mmtm => self.x_mmtm(bus, kind, b, op),
            Mods => self.x_mods(bus, kind, b, op),
            Modu => self.x_modu(bus, kind, b, op),
            Mpys => self.x_mpys(bus, kind, b, op),
            Mpyu => self.x_mpyu(bus, kind, b, op),
            Neg | Negb => self.x_neg(bus, kind, b, op),
            Nop => self.x_nop(bus, kind, b, op),
            Not => self.x_not(bus, kind, b, op),
            Setf0 | Setf1 => self.x_setf0(bus, kind, b, op),
            Sext0 | Sext1 => self.x_sext0(bus, kind, b, op),
            Zext0 | Zext1 => self.x_zext0(bus, kind, b, op),
            RlK | RlR => self.x_rl_k(bus, kind, b, op),
            SlaK | SlaR => self.x_sla_k(bus, kind, b, op),
            SllK | SllR => self.x_sll_k(bus, kind, b, op),
            SraK | SraR => self.x_sra_k(bus, kind, b, op),
            SrlK | SrlR => self.x_srl_k(bus, kind, b, op),
            Sub | Subb | SubiW | SubiL | Subk => self.x_sub(bus, kind, b, op),
            MoviW | MoviL => self.x_movi_w(bus, kind, b, op),
            Movk => self.x_movk(bus, kind, b, op),
            MovbRn => self.x_movb_rn(bus, kind, b, op),
            MovbNr => self.x_movb_nr(bus, kind, b, op),
            MovbNn => self.x_movb_nn(bus, kind, b, op),
            MovbRNo => self.x_movb_r_no(bus, kind, b, op),
            MovbNoR => self.x_movb_no_r(bus, kind, b, op),
            MovbNoNo => self.x_movb_no_no(bus, kind, b, op),
            MovbRa => self.x_movb_ra(bus, kind, b, op),
            MovbAr => self.x_movb_ar(bus, kind, b, op),
            MovbAa => self.x_movb_aa(bus, kind, b, op),
            MoveRr | MoveRrX => self.x_move_rr(bus, kind, b, op),
            Move0Rn | Move1Rn => self.x_move0_rn(bus, kind, b, op),
            Move0RDn | Move1RDn => self.x_move0_r_dn(bus, kind, b, op),
            Move0RNi | Move1RNi => self.x_move0_r_ni(bus, kind, b, op),
            Move0Nr | Move1Nr => self.x_move0_nr(bus, kind, b, op),
            Move0DnR | Move1DnR => self.x_move0_dn_r(bus, kind, b, op),
            Move0NiR | Move1NiR => self.x_move0_ni_r(bus, kind, b, op),
            Move0Nn | Move1Nn => self.x_move0_nn(bus, kind, b, op),
            Move0DnDn | Move1DnDn => self.x_move0_dn_dn(bus, kind, b, op),
            Move0NiNi | Move1NiNi => self.x_move0_ni_ni(bus, kind, b, op),
            Move0RNo | Move1RNo => self.x_move0_r_no(bus, kind, b, op),
            Move0NoR | Move1NoR => self.x_move0_no_r(bus, kind, b, op),
            Move0NoNi | Move1NoNi => self.x_move0_no_ni(bus, kind, b, op),
            Move0NoNo | Move1NoNo => self.x_move0_no_no(bus, kind, b, op),
            Move0Ra | Move1Ra => self.x_move0_ra(bus, kind, b, op),
            Move0Ar | Move1Ar => self.x_move0_ar(bus, kind, b, op),
            Move0ANi | Move1ANi => self.x_move0_a_ni(bus, kind, b, op),
            Move0Aa | Move1Aa => self.x_move0_aa(bus, kind, b, op),
            Call => self.x_call(bus, kind, b, op),
            Callr => self.x_callr(bus, kind, b, op),
            Calla => self.x_calla(bus, kind, b, op),
            Dsj | Dsjeq | Dsjne => self.x_dsj(bus, kind, b, op),
            Dsjs => self.x_dsjs(bus, kind, b, op),
            Emu => self.x_emu(bus, kind, b, op),
            Exgpc => self.x_exgpc(bus, kind, b, op),
            Getpc => self.x_getpc(bus, kind, b, op),
            Getst => self.x_getst(bus, kind, b, op),
            Jump => self.x_jump(bus, kind, b, op),
            Popst => self.x_popst(bus, kind, b, op),
            Pushst => self.x_pushst(bus, kind, b, op),
            Putst => self.x_putst(bus, kind, b, op),
            Reti => self.x_reti(bus, kind, b, op),
            Rets => self.x_rets(bus, kind, b, op),
            Rev => self.x_rev(bus, kind, b, op),
            Trap => self.x_trap(bus, kind, b, op),
            Illop => self.x_illop(bus, kind, b, op),
            Unimpl => self.x_unimpl(bus, kind, b, op),
            _ => self.x_jcc(bus, kind, op),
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

    /// The conditional and absolute jumps (the remaining opcode kinds).
    #[inline(always)]
    pub fn x_jcc(&mut self, bus: &mut impl Bus, kind: Op, op: u16) {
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
