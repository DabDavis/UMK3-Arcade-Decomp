//! ADSP-2105 interpreter.
//!
//! A port of MAME's ADSP-21xx core (src/devices/cpu/adsp2100, BSD-3-Clause,
//! Aaron Giles), ADSP-2101/2105 paths only. Arithmetic follows MAME exactly,
//! including its 32-bit wraparound in the multiplier, so the DCS sound program
//! produces the same samples; it is checked instruction by instruction against
//! MAME traces.
//!
//! Every instruction takes one cycle. `run` behaves like MAME's
//! `execute_run`: interrupts are checked when a slice starts (and when IMASK,
//! ICNTL or IFC change or RTI pops the status), and a jump to itself or IDLE
//! ends the slice.

/// Program (24-bit words) and data (16-bit) memory, both 14-bit addresses.
pub trait Bus {
    fn data_read(&mut self, addr: u32) -> u16;
    fn data_write(&mut self, addr: u32, data: u16);
    fn program_read(&mut self, addr: u32) -> u32;
    fn program_write(&mut self, addr: u32, data: u32);
    /// Called before each instruction with the cycle count at its start.
    fn clock(&mut self, _cycles: u64) {}
    /// A count of accesses with side effects or time-dependent results
    /// (writes, I/O reads), or None if the bus does not keep one. With a
    /// count, `run_slice` may skip spin loops (see there).
    fn effects(&self) -> Option<u64> {
        None
    }
    /// Run recompiled code at the CPU's PC, if the bus has some (see
    /// `run_slice`). Returns false if it ran nothing.
    fn run_block(&mut self, _cpu: &mut Adsp) -> bool {
        false
    }
}

/// The whole CPU state that decides what the next instructions do, for
/// spotting a spin loop (an iteration that ends in the state it began).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    regs: [u32; 13],
    core: Core,
    alt: Core,
    i: [u32; 8],
    m: [i32; 8],
    l: [u32; 8],
    base: [u32; 8],
    px: u8,
    flags: [u8; 5],
    loop_stack: [u32; LOOP_STACK_DEPTH],
    cntr_stack: [u32; CNTR_STACK_DEPTH],
    pc_stack: [u32; PC_STACK_DEPTH],
    stat_stack: [[u32; 3]; STAT_STACK_DEPTH],
    sps: [usize; 4],
    irq: [bool; 12],
}

/// Things the core reports to the board, in the instruction that caused them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A write to a SPORT transmit register (TX0 = 0, TX1 = 1).
    SportTx(u8, u16),
    /// MSTAT's timer-enable bit changed.
    TimerEnable(bool),
}

// Interrupt lines (MAME ADSP2105_*).
pub const IRQ0: usize = 0;
pub const IRQ1: usize = 1;
pub const IRQ2: usize = 2;
pub const SPORT0_RX: usize = 3;
pub const SPORT0_TX: usize = 4;
pub const TIMER: usize = 5;

const SSFLAG: u32 = 0x80;
const MVFLAG: u32 = 0x40;
const QFLAG: u32 = 0x20;
const SFLAG: u32 = 0x10;
const CFLAG: u32 = 0x08;
const VFLAG: u32 = 0x04;
const NFLAG: u32 = 0x02;
const ZFLAG: u32 = 0x01;

const MSTAT_BANK: u32 = 0x01;
const MSTAT_REVERSE: u32 = 0x02;
const MSTAT_STICKYV: u32 = 0x04;
const MSTAT_SATURATE: u32 = 0x08;
const MSTAT_INTEGER: u32 = 0x10;
const MSTAT_TIMER: u32 = 0x20;
const MSTAT_GOMODE: u32 = 0x40;

const PC_EMPTY: u32 = 0x01;
const PC_OVER: u32 = 0x02;
const COUNT_EMPTY: u32 = 0x04;
const COUNT_OVER: u32 = 0x08;
const STATUS_EMPTY: u32 = 0x10;
const STATUS_OVER: u32 = 0x20;
const LOOP_EMPTY: u32 = 0x40;
const LOOP_OVER: u32 = 0x80;

const PC_STACK_DEPTH: usize = 16;
const CNTR_STACK_DEPTH: usize = 4;
const STAT_STACK_DEPTH: usize = 4;
const LOOP_STACK_DEPTH: usize = 4;

/// The computational registers; MSTAT bit 0 swaps them with the alternate set.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Core {
    pub ax0: u16,
    pub ax1: u16,
    pub ay0: u16,
    pub ay1: u16,
    pub ar: u16,
    pub af: u16,
    pub mx0: u16,
    pub mx1: u16,
    pub my0: u16,
    pub my1: u16,
    /// MR0 = bits 0-15, MR1 = 16-31, MR2 = 32-47; MAME keeps all 64 bits.
    pub mr: u64,
    pub mf: u16,
    pub si: u16,
    pub se: u16,
    pub sb: u16,
    /// SR0 = bits 0-15, SR1 = 16-31.
    pub sr: u32,
}

impl Core {
    pub fn mr0(&self) -> u16 {
        self.mr as u16
    }
    pub fn mr1(&self) -> u16 {
        (self.mr >> 16) as u16
    }
    pub fn mr2(&self) -> u16 {
        (self.mr >> 32) as u16
    }
    fn set_mr(&mut self, slot: u32, v: u16) {
        let sh = 16 * slot;
        self.mr = (self.mr & !(0xffffu64 << sh)) | (v as u64) << sh;
    }
    pub fn sr0(&self) -> u16 {
        self.sr as u16
    }
    pub fn sr1(&self) -> u16 {
        (self.sr >> 16) as u16
    }
    /// ALU X operand: AX0 AX1 AR MR0 MR1 MR2 SR0 SR1.
    #[inline(always)]
    fn alu_x(&self, x: u32) -> u16 {
        match x {
            0 => self.ax0,
            1 => self.ax1,
            _ => self.common_x(x),
        }
    }
    /// ALU Y operand: AY0 AY1 AF 0.
    #[inline(always)]
    fn alu_y(&self, y: u32) -> u16 {
        [self.ay0, self.ay1, self.af, 0][y as usize]
    }
    /// MAC X operand: MX0 MX1 AR MR0 MR1 MR2 SR0 SR1.
    #[inline(always)]
    fn mac_x(&self, x: u32) -> u16 {
        match x {
            0 => self.mx0,
            1 => self.mx1,
            _ => self.common_x(x),
        }
    }
    /// MAC Y operand: MY0 MY1 MF 0.
    #[inline(always)]
    fn mac_y(&self, y: u32) -> u16 {
        [self.my0, self.my1, self.mf, 0][y as usize]
    }
    /// Shifter X operand: SI SI AR MR0 MR1 MR2 SR0 SR1.
    #[inline(always)]
    fn shift_x(&self, x: u32) -> u16 {
        match x {
            0 | 1 => self.si,
            _ => self.common_x(x),
        }
    }
    #[inline(always)]
    fn common_x(&self, x: u32) -> u16 {
        match x {
            2 => self.ar,
            3 => self.mr0(),
            4 => self.mr1(),
            5 => self.mr2(),
            6 => self.sr0(),
            _ => self.sr1(),
        }
    }
}

pub struct Adsp {
    pub pc: u32,
    pub ppc: u32,
    pub loop_addr: u32,
    pub loop_condition: u32,
    pub cntr: u32,
    pub astat: u32,
    pub sstat: u32,
    pub mstat: u32,
    mstat_prev: u32,
    astat_clear: u32,
    pub idle: bool,
    pub core: Core,
    pub alt: Core,
    pub i: [u32; 8],
    pub m: [i32; 8],
    pub l: [u32; 8],
    lmask: [u32; 8],
    pub base: [u32; 8],
    pub px: u8,
    pub loop_stack: [u32; LOOP_STACK_DEPTH],
    pub cntr_stack: [u32; CNTR_STACK_DEPTH],
    pub pc_stack: [u32; PC_STACK_DEPTH],
    pub stat_stack: [[u32; 3]; STAT_STACK_DEPTH],
    pub pc_sp: usize,
    pub cntr_sp: usize,
    pub stat_sp: usize,
    pub loop_sp: usize,
    pub flagout: u8,
    pub flagin: u8,
    pub fl0: u8,
    pub fl1: u8,
    pub fl2: u8,
    pub imask: u32,
    pub icntl: u32,
    pub ifc: u32,
    pub irq_state: [bool; 6],
    pub irq_latch: [bool; 6],
    /// Cycles left in the current slice (MAME m_icount).
    pub icount: i32,
    /// Cycles executed, counting the current slice so far.
    pub cycles: u64,
    /// Board events from the last instruction (`Event`), with the cycle count
    /// at its start.
    pub events: Vec<(u64, Event)>,
    reverse_table: Vec<u16>,
    /// Set by a conditional jump that went backwards a short way.
    pub jumped_back: bool,
}

impl Default for Adsp {
    fn default() -> Self {
        Self::new()
    }
}

/// MAME's m_mask_table: the circular-buffer base mask for a length.
fn mask_for_length(i: u32) -> u32 {
    match i {
        i if i > 0x2000 => 0x0000,
        i if i > 0x1000 => 0x2000,
        i if i > 0x0800 => 0x3000,
        i if i > 0x0400 => 0x3800,
        i if i > 0x0200 => 0x3c00,
        i if i > 0x0100 => 0x3e00,
        i if i > 0x0080 => 0x3f00,
        i if i > 0x0040 => 0x3f80,
        i if i > 0x0020 => 0x3fc0,
        i if i > 0x0010 => 0x3fe0,
        i if i > 0x0008 => 0x3ff0,
        i if i > 0x0004 => 0x3ff8,
        i if i > 0x0002 => 0x3ffc,
        i if i > 0x0001 => 0x3ffe,
        _ => 0x3fff,
    }
}

fn sext(v: i32, bits: u32) -> i32 {
    (v << (32 - bits)) >> (32 - bits)
}

fn bits(op: u32, start: u32, n: u32) -> u32 {
    (op >> start) & ((1 << n) - 1)
}

impl Adsp {
    pub fn new() -> Self {
        let reverse_table = (0..0x4000u32).map(|i| ((i as u16).reverse_bits() >> 2) & 0x3fff).collect();
        Adsp {
            pc: 0,
            ppc: 0,
            loop_addr: 0,
            loop_condition: 0,
            cntr: 0,
            astat: 0,
            sstat: 0,
            mstat: 0,
            mstat_prev: 0,
            astat_clear: 0,
            idle: false,
            core: Core::default(),
            alt: Core::default(),
            i: [0; 8],
            m: [0; 8],
            l: [0; 8],
            lmask: [0; 8],
            base: [0; 8],
            px: 0,
            loop_stack: [0; LOOP_STACK_DEPTH],
            cntr_stack: [0; CNTR_STACK_DEPTH],
            pc_stack: [0; PC_STACK_DEPTH],
            stat_stack: [[0; 3]; STAT_STACK_DEPTH],
            pc_sp: 0,
            cntr_sp: 0,
            stat_sp: 0,
            loop_sp: 0,
            flagout: 0,
            flagin: 0,
            fl0: 0,
            fl1: 0,
            fl2: 0,
            imask: 0,
            icntl: 0,
            ifc: 0,
            irq_state: [false; 6],
            irq_latch: [false; 6],
            icount: 0,
            jumped_back: false,
            cycles: 0,
            events: vec![],
            reverse_table,
        }
    }

    /// MAME device_reset (registers not listed keep their values).
    pub fn reset(&mut self) {
        for n in 0..8 {
            self.update_l(n);
        }
        self.pc = 0;
        self.ppc = 0;
        self.loop_addr = 0xffff;
        self.loop_condition = 0;
        self.astat_clear = !(CFLAG | VFLAG | NFLAG | ZFLAG);
        self.mstat = 0;
        self.sstat = 0x55;
        self.idle = false;
        self.update_mstat();
        self.pc_sp = 0;
        self.cntr_sp = 0;
        self.stat_sp = 0;
        self.loop_sp = 0;
        self.flagout = 0;
        self.flagin = 0;
        self.fl0 = 0;
        self.fl1 = 0;
        self.fl2 = 0;
        self.imask = 0;
        self.irq_state = [false; 6];
        self.irq_latch = [false; 6];
    }

    /// MAME load_boot_data: `src` is the 8-bit boot ROM page; returns the
    /// 24-bit words for internal program RAM.
    pub fn boot_words(src: &[u8]) -> Vec<u32> {
        let pagelen = (src[3] as usize + 1) * 8;
        (0..pagelen)
            .map(|i| (src[i * 4] as u32) << 16 | (src[i * 4 + 1] as u32) << 8 | src[i * 4 + 2] as u32)
            .collect()
    }

    /// MAME execute_set_input: the latch is set on a rising edge.
    pub fn set_input(&mut self, line: usize, state: bool) {
        if state && !self.irq_state[line] {
            self.irq_latch[line] = true;
        }
        self.irq_state[line] = state;
    }

    pub fn set_i(&mut self, n: usize, v: u32) {
        self.i[n] = v & 0x3fff;
        self.update_i(n);
    }

    // ---------------------------------------------------------------- status

    fn update_mstat(&mut self) {
        if (self.mstat ^ self.mstat_prev) & MSTAT_BANK != 0 {
            std::mem::swap(&mut self.core, &mut self.alt);
        }
        if (self.mstat ^ self.mstat_prev) & MSTAT_TIMER != 0 {
            self.event(Event::TimerEnable(self.mstat & MSTAT_TIMER != 0));
        }
        self.astat_clear = if self.mstat & MSTAT_STICKYV != 0 {
            !(CFLAG | NFLAG | ZFLAG)
        } else {
            !(CFLAG | VFLAG | NFLAG | ZFLAG)
        };
        self.mstat_prev = self.mstat;
    }

    fn event(&mut self, e: Event) {
        let now = self.now();
        self.events.push((now, e));
    }

    /// Cycle count at the start of the current instruction.
    pub fn now(&self) -> u64 {
        self.cycles
    }

    // ---------------------------------------------------------------- stacks

    fn pc_stack_top(&self) -> u32 {
        self.pc_stack[self.pc_sp.saturating_sub(1)]
    }

    fn pc_stack_push(&mut self) {
        let pc = self.pc;
        self.pc_stack_push_val(pc);
    }

    fn pc_stack_push_val(&mut self, val: u32) {
        if self.pc_sp < PC_STACK_DEPTH {
            self.pc_stack[self.pc_sp] = val;
            self.pc_sp += 1;
            self.sstat &= !PC_EMPTY;
        } else {
            self.sstat |= PC_OVER;
        }
    }

    fn pc_stack_pop(&mut self) {
        self.pc = self.pc_stack_pop_val();
    }

    fn pc_stack_pop_val(&mut self) -> u32 {
        if self.pc_sp > 0 {
            self.pc_sp -= 1;
            if self.pc_sp == 0 {
                self.sstat |= PC_EMPTY;
            }
        }
        self.pc_stack[self.pc_sp]
    }

    fn cntr_stack_push(&mut self) {
        if self.cntr_sp < CNTR_STACK_DEPTH {
            self.cntr_stack[self.cntr_sp] = self.cntr;
            self.cntr_sp += 1;
            self.sstat &= !COUNT_EMPTY;
        } else {
            self.sstat |= COUNT_OVER;
        }
    }

    fn cntr_stack_pop(&mut self) {
        if self.cntr_sp > 0 {
            self.cntr_sp -= 1;
            if self.cntr_sp == 0 {
                self.sstat |= COUNT_EMPTY;
            }
        }
        self.cntr = self.cntr_stack[self.cntr_sp];
    }

    fn loop_stack_push(&mut self, value: u32) {
        if self.loop_sp < LOOP_STACK_DEPTH {
            self.loop_stack[self.loop_sp] = value;
            self.loop_sp += 1;
            self.loop_addr = value >> 4;
            self.loop_condition = value & 15;
            self.sstat &= !LOOP_EMPTY;
        } else {
            self.sstat |= LOOP_OVER;
        }
    }

    fn loop_stack_pop(&mut self) {
        if self.loop_sp > 0 {
            self.loop_sp -= 1;
            if self.loop_sp == 0 {
                self.loop_addr = 0xffff;
                self.loop_condition = 0;
                self.sstat |= LOOP_EMPTY;
            } else {
                let v = self.loop_stack[self.loop_sp - 1];
                self.loop_addr = v >> 4;
                self.loop_condition = v & 15;
            }
        }
    }

    fn stat_stack_push(&mut self) {
        if self.stat_sp < STAT_STACK_DEPTH {
            self.stat_stack[self.stat_sp] = [self.mstat, self.imask, self.astat];
            self.stat_sp += 1;
            self.sstat &= !STATUS_EMPTY;
        } else {
            self.sstat |= STATUS_OVER;
        }
    }

    fn stat_stack_pop(&mut self) {
        if self.stat_sp > 0 {
            self.stat_sp -= 1;
            if self.stat_sp == 0 {
                self.sstat |= STATUS_EMPTY;
            }
        }
        let [m, i, a] = self.stat_stack[self.stat_sp];
        self.mstat = m;
        self.update_mstat();
        self.imask = i;
        self.astat = a;
        self.check_irqs();
    }

    // ------------------------------------------------------------ conditions

    #[inline(always)]
    fn condition(&mut self, c: u32) -> bool {
        let a = self.astat;
        let az = a & ZFLAG != 0;
        let an = a & NFLAG != 0;
        let av = a & VFLAG != 0;
        let ac = a & CFLAG != 0;
        let mv = a & MVFLAG != 0;
        let as_ = a & SFLAG != 0;
        match c {
            0 => az,
            1 => !az,
            2 => !((an ^ av) | az),
            3 => (an ^ av) | az,
            4 => an ^ av,
            5 => !(an ^ av),
            6 => av,
            7 => !av,
            8 => ac,
            9 => !ac,
            10 => as_,
            11 => !as_,
            12 => mv,
            13 => !mv,
            14 => {
                // MAME slow_condition: CE (counter expired)
                self.cntr = self.cntr.wrapping_sub(1);
                if (self.cntr as i32) > 0 {
                    true
                } else {
                    self.cntr_stack_pop();
                    false
                }
            }
            _ => true,
        }
    }

    // ------------------------------------------------------------- registers

    fn update_i(&mut self, n: usize) {
        self.base[n] = self.i[n] & self.lmask[n];
    }

    fn update_l(&mut self, n: usize) {
        self.lmask[n] = mask_for_length(self.l[n] & 0x3fff);
        self.base[n] = self.i[n] & self.lmask[n];
    }

    #[inline(always)]
    fn write_reg0(&mut self, r: u32, val: i32) {
        let c = &mut self.core;
        let v = val as u16;
        match r {
            0x0 => c.ax0 = v,
            0x1 => c.ax1 = v,
            0x2 => c.mx0 = v,
            0x3 => c.mx1 = v,
            0x4 => c.ay0 = v,
            0x5 => c.ay1 = v,
            0x6 => c.my0 = v,
            0x7 => c.my1 = v,
            0x8 => c.si = v,
            0x9 => c.se = val as i8 as u16,
            0xa => c.ar = v,
            0xb => c.set_mr(0, v),
            0xc => {
                c.set_mr(1, v);
                c.set_mr(2, ((v as i16) >> 15) as u16);
            }
            0xd => c.set_mr(2, val as i8 as u16),
            0xe => c.sr = (c.sr & 0xffff_0000) | v as u32,
            _ => c.sr = (c.sr & 0xffff) | (v as u32) << 16,
        }
    }

    #[inline(always)]
    fn write_reg12(&mut self, n: usize, r: u32, val: i32) {
        match r >> 2 {
            0 => {
                self.i[n] = val as u32 & 0x3fff;
                self.update_i(n);
            }
            1 => self.m[n] = sext(val, 14),
            2 => {
                self.l[n] = val as u32 & 0x3fff;
                self.update_l(n);
            }
            _ => {} // invalid register (MAME logs it)
        }
    }

    #[inline(always)]
    fn write_reg1(&mut self, r: u32, val: i32) {
        self.write_reg12((r & 3) as usize, r, val);
    }

    #[inline(always)]
    fn write_reg2(&mut self, r: u32, val: i32) {
        self.write_reg12(4 + (r & 3) as usize, r, val);
    }

    #[inline(always)]
    fn write_reg3(&mut self, r: u32, val: i32) {
        match r {
            0x0 => self.astat = val as u32 & 0xff,
            0x1 => {
                self.mstat = val as u32 & 0x7f;
                self.update_mstat();
            }
            0x3 => {
                self.imask = val as u32 & 0x3f;
                self.check_irqs();
            }
            0x4 => {
                self.icntl = val as u32 & 0x1f;
                self.check_irqs();
            }
            0x5 => {
                self.cntr_stack_push();
                self.cntr = val as u32 & 0x3fff;
            }
            0x6 => self.core.sb = sext(val, 5) as u16,
            0x7 => self.px = val as u8,
            0x9 => self.event(Event::SportTx(0, val as u16)),
            0xb => self.event(Event::SportTx(1, val as u16)),
            0xc => {
                self.ifc = val as u32;
                let b = |n: u32| val as u32 >> n & 1 != 0;
                // clear
                if b(1) {
                    self.irq_latch[IRQ0] = false;
                }
                if b(2) {
                    self.irq_latch[IRQ1] = false;
                }
                if b(3) {
                    self.irq_latch[SPORT0_RX] = false;
                }
                if b(4) {
                    self.irq_latch[SPORT0_TX] = false;
                }
                if b(5) {
                    self.irq_latch[IRQ2] = false;
                }
                // force
                if b(7) {
                    self.irq_latch[IRQ0] = true;
                }
                if b(8) {
                    self.irq_latch[IRQ1] = true;
                }
                if b(9) {
                    self.irq_latch[SPORT0_RX] = true;
                }
                if b(10) {
                    self.irq_latch[SPORT0_TX] = true;
                }
                if b(11) {
                    self.irq_latch[IRQ2] = true;
                }
                self.check_irqs();
            }
            0xd => self.cntr = val as u32 & 0x3fff,
            0xf => self.pc_stack_push_val(val as u32 & 0x3fff),
            _ => {} // invalid register (MAME logs it)
        }
    }

    #[inline(always)]
    fn read_reg0(&self, r: u32) -> i32 {
        let c = &self.core;
        let v = match r {
            0x0 => c.ax0,
            0x1 => c.ax1,
            0x2 => c.mx0,
            0x3 => c.mx1,
            0x4 => c.ay0,
            0x5 => c.ay1,
            0x6 => c.my0,
            0x7 => c.my1,
            0x8 => c.si,
            0x9 => c.se,
            0xa => c.ar,
            0xb => c.mr0(),
            0xc => c.mr1(),
            0xd => c.mr2(),
            0xe => c.sr0(),
            _ => c.sr1(),
        };
        v as i16 as i32
    }

    #[inline(always)]
    fn read_reg12(&self, n: usize, r: u32) -> i32 {
        match r >> 2 {
            0 => self.i[n] as i32,
            1 => self.m[n],
            _ => self.l[n] as i32,
        }
    }

    #[inline(always)]
    fn read_reg1(&self, r: u32) -> i32 {
        self.read_reg12((r & 3) as usize, r)
    }

    #[inline(always)]
    fn read_reg2(&self, r: u32) -> i32 {
        self.read_reg12(4 + (r & 3) as usize, r)
    }

    #[inline(always)]
    fn read_reg3(&mut self, r: u32) -> i32 {
        match r {
            0x0 => self.astat as i32,
            0x1 => self.mstat as i32,
            0x2 => self.sstat as i32,
            0x3 => self.imask as i32,
            0x4 => self.icntl as i32,
            0x5 => self.cntr as i32,
            0x6 => self.core.sb as i16 as i32,
            0x7 => self.px as i32,
            0x8 | 0xa => 0, // SPORT receive: nothing connected on DCS
            0xf => self.pc_stack_pop_val() as i32,
            _ => 0,
        }
    }

    // ------------------------------------------------------ address generators

    #[inline(always)]
    fn dag(&mut self, ireg: usize, mreg: usize) -> u32 {
        let base = self.base[ireg];
        let addr = self.i[ireg];
        let l = self.l[ireg];
        let mut i = (addr as i32).wrapping_add(self.m[mreg]) as u32 & 0x3fff;
        if i < base {
            i += l;
        } else if i >= base + l {
            i -= l;
        }
        self.i[ireg] = i;
        addr
    }

    #[inline(always)]
    fn modify_address(&mut self, ireg: usize, mreg: usize) {
        self.dag(ireg, mreg);
    }

    #[inline(always)]
    fn dag1(&mut self, op: u32) -> u32 {
        let a = self.dag(bits(op, 2, 2) as usize, bits(op, 0, 2) as usize);
        if self.mstat & MSTAT_REVERSE != 0 {
            self.reverse_table[(a & 0x3fff) as usize] as u32
        } else {
            a
        }
    }

    #[inline(always)]
    fn dag2(&mut self, op: u32) -> u32 {
        self.dag(4 + bits(op, 2, 2) as usize, 4 + bits(op, 0, 2) as usize)
    }

    #[inline(always)]
    fn data_read_dag1<B: Bus>(&mut self, bus: &mut B, op: u32) -> i32 {
        let a = self.dag1(op);
        bus.data_read(a) as i32
    }

    #[inline(always)]
    fn data_write_dag1<B: Bus>(&mut self, bus: &mut B, op: u32, val: i32) {
        let a = self.dag1(op);
        bus.data_write(a, val as u16);
    }

    #[inline(always)]
    fn data_read_dag2<B: Bus>(&mut self, bus: &mut B, op: u32) -> i32 {
        let a = self.dag2(op);
        bus.data_read(a) as i32
    }

    #[inline(always)]
    fn data_write_dag2<B: Bus>(&mut self, bus: &mut B, op: u32, val: i32) {
        let a = self.dag2(op);
        bus.data_write(a, val as u16);
    }

    #[inline(always)]
    fn pgm_read_dag2<B: Bus>(&mut self, bus: &mut B, op: u32) -> i32 {
        let a = self.dag2(op);
        let res = bus.program_read(a);
        self.px = res as u8;
        (res >> 8) as i32
    }

    #[inline(always)]
    fn pgm_write_dag2<B: Bus>(&mut self, bus: &mut B, op: u32, val: i32) {
        let a = self.dag2(op);
        bus.program_write(a, ((val << 8) as u32 | self.px as u32) & 0xff_ffff);
    }

    // --------------------------------------------------------------------- ALU

    fn calc_nz(&mut self, r: i32) {
        self.astat &= self.astat_clear;
        self.astat |= ((r >> 14) & 0x02) as u32;
        self.astat |= ((r & 0xffff) == 0) as u32;
    }

    fn calc_nzv(&mut self, s: i32, d: i32, r: i32) {
        self.calc_nz(r);
        self.astat |= (((s ^ d ^ r ^ (r >> 1)) >> 13) & 0x04) as u32;
    }

    fn calc_nzvc(&mut self, s: i32, d: i32, r: i32) {
        self.calc_nzv(s, d, r);
        self.astat |= ((r >> 13) & 0x08) as u32;
    }

    fn calc_nzvc_sub(&mut self, s: i32, d: i32, r: i32) {
        self.calc_nzv(s, d, r);
        self.astat |= ((!r >> 13) & 0x08) as u32;
    }

    /// The ALU function of `op`; returns the result (not yet stored).
    #[inline(always)]
    fn alu(&mut self, op: u32) -> i32 {
        let x = self.core.alu_x(bits(op, 8, 3)) as i32;
        let y = self.core.alu_y(bits(op, 11, 2)) as i32;
        let c = ((self.astat & CFLAG) >> 3) as i32;
        match bits(op, 13, 4) {
            0x0 => {
                self.calc_nz(y);
                y
            }
            0x1 => {
                let r = y + 1;
                self.calc_nz(r);
                if y == 0x7fff {
                    self.astat |= VFLAG;
                } else if y == 0xffff {
                    self.astat |= CFLAG;
                }
                r
            }
            0x2 => {
                let y = y + c;
                let r = x + y;
                self.calc_nzvc(x, y, r);
                r
            }
            0x3 => {
                let r = x + y;
                self.calc_nzvc(x, y, r);
                r
            }
            0x4 => {
                let r = y ^ 0xffff;
                self.calc_nz(r);
                r
            }
            0x5 => {
                let r = -y;
                self.calc_nz(r);
                if y == 0x8000 {
                    self.astat |= VFLAG;
                }
                if y == 0 {
                    self.astat |= CFLAG;
                }
                r
            }
            0x6 => {
                let r = x - y + c - 1;
                self.calc_nzvc_sub(x, y, r);
                r
            }
            0x7 => {
                let r = x - y;
                self.calc_nzvc_sub(x, y, r);
                r
            }
            0x8 => {
                let r = y - 1;
                self.calc_nz(r);
                if y == 0x8000 {
                    self.astat |= VFLAG;
                } else if y == 0 {
                    self.astat |= CFLAG;
                }
                r
            }
            0x9 => {
                let r = y - x;
                self.calc_nzvc_sub(y, x, r);
                r
            }
            0xa => {
                let r = y - x + c - 1;
                self.calc_nzvc_sub(y, x, r);
                r
            }
            0xb => {
                let r = x ^ 0xffff;
                self.calc_nz(r);
                r
            }
            0xc => {
                let r = x & y;
                self.calc_nz(r);
                r
            }
            0xd => {
                let r = x | y;
                self.calc_nz(r);
                r
            }
            0xe => {
                let r = x ^ y;
                self.calc_nz(r);
                r
            }
            _ => {
                let r = if x & 0x8000 != 0 { -x } else { x };
                self.astat &= self.astat_clear;
                self.astat &= !SFLAG;
                if x == 0 {
                    self.astat |= ZFLAG;
                }
                if x == 0x8000 {
                    self.astat |= NFLAG | VFLAG;
                }
                if x & 0x8000 != 0 {
                    self.astat |= SFLAG;
                }
                r
            }
        }
    }

    #[inline(always)]
    fn alu_op_ar(&mut self, op: u32) {
        let mut r = self.alu(op);
        if self.mstat & MSTAT_SATURATE != 0 && self.astat & VFLAG != 0 {
            r = if self.astat & CFLAG != 0 { -32768 } else { 32767 };
        }
        self.core.ar = r as u16;
    }

    #[inline(always)]
    fn alu_op_af(&mut self, op: u32) {
        let r = self.alu(op);
        self.core.af = r as u16;
    }

    // --------------------------------------------------------------------- MAC

    /// The multiplier function of `op`; None for the no-op.
    #[inline(always)]
    fn mac(&self, op: u32) -> Option<i64> {
        let shift = if self.mstat & MSTAT_INTEGER != 0 { 0 } else { 1 };
        let xr = self.core.mac_x(bits(op, 8, 3));
        let yr = self.core.mac_y(bits(op, 11, 2));
        let (xs, xu) = (xr as i16 as i32, xr as i32);
        let (ys, yu) = (yr as i16 as i32, yr as i32);
        let f = bits(op, 13, 4);
        let (x, y) = match f {
            0 => return None,
            1..=4 | 8 | 0xc => (xs, ys),
            5 | 9 | 0xd => (xs, yu),
            6 | 0xa | 0xe => (xu, ys),
            _ => (xu, yu),
        };
        let temp = x.wrapping_mul(y).wrapping_shl(shift);
        let mr = self.core.mr as i64;
        let mut res = match f {
            1 | 4..=7 => temp as i64,
            2 | 8..=0xb => mr.wrapping_add(temp as i64),
            _ => mr.wrapping_sub(temp as i64),
        };
        if (1..=3).contains(&f) {
            // round
            res = res.wrapping_add(0x8000);
            if temp & 0xffff == 0x8000 {
                res &= !0x10000;
            }
        }
        Some(res)
    }

    #[inline(always)]
    fn mac_op_mr(&mut self, op: u32) {
        if let Some(res) = self.mac(op) {
            let t = (res >> 31) & 0x1ff;
            self.astat &= !MVFLAG;
            if t != 0 && t != 0x1ff {
                self.astat |= MVFLAG;
            }
            self.core.mr = res as u64;
        }
    }

    #[inline(always)]
    fn mac_op_mf(&mut self, op: u32) {
        if let Some(res) = self.mac(op) {
            self.core.mf = ((res as u32) >> 16) as u16;
        }
    }

    // ----------------------------------------------------------------- shifter

    #[inline(always)]
    fn shift(&mut self, op: u32, sc: i8, exp: bool) {
        let xr = self.core.shift_x(bits(op, 8, 3));
        let (xs, xu) = (xr as i16 as i32, xr as i32);
        let sc = sc as i32;
        let f = bits(op, 11, 4);
        let or = f & 1 != 0;
        let res: u32 = match f {
            0 | 1 => {
                let x = xu << 16;
                if sc > 0 {
                    if sc < 32 { x.wrapping_shl(sc as u32) as u32 } else { 0 }
                } else if sc > -32 {
                    (x as u32) >> -sc
                } else {
                    0
                }
            }
            2 | 3 => {
                if sc > 0 {
                    if sc < 32 { xu.wrapping_shl(sc as u32) as u32 } else { 0 }
                } else if sc > -32 {
                    (xu >> -sc) as u32
                } else {
                    0
                }
            }
            4..=7 => {
                let x = if f < 6 { xs << 16 } else { xs };
                if sc > 0 {
                    if sc < 32 { x.wrapping_shl(sc as u32) as u32 } else { 0 }
                } else if sc > -32 {
                    (x >> -sc) as u32
                } else {
                    (x >> 31) as u32
                }
            }
            8 | 9 => {
                let x = xs << 16;
                if sc > 0 {
                    let x = (((x as u32) >> 1) | ((self.astat & CFLAG) << 28)) as i32;
                    x.wrapping_shr((sc - 1) as u32) as u32
                } else if sc > -32 {
                    x.wrapping_shl(-sc as u32) as u32
                } else {
                    0
                }
            }
            0xa | 0xb => {
                if sc > 0 {
                    if sc < 32 { (xu >> sc) as u32 } else { 0 }
                } else if sc > -32 {
                    xu.wrapping_shl(-sc as u32) as u32
                } else {
                    0
                }
            }
            _ if !exp => return,
            0xc => {
                let r = self.exp_hi(xs);
                self.core.se = (-r) as u16;
                return;
            }
            0xd => {
                if self.astat & VFLAG != 0 {
                    self.core.se = 1;
                    if xs < 0 {
                        self.astat &= !SSFLAG;
                    } else {
                        self.astat |= SSFLAG;
                    }
                } else {
                    let r = self.exp_hi(xs);
                    self.core.se = (-r) as u16;
                }
                return;
            }
            0xe => {
                if self.core.se as i16 == -15 {
                    let v = if self.astat & SSFLAG != 0 { !xs } else { xs };
                    let r = ((v & 0xffff) as u32).leading_zeros() as i32 - 1;
                    self.core.se = (-r) as u16;
                }
                return;
            }
            _ => {
                let v = if xs < 0 { !xs } else { xs };
                let r = (v as u32).leading_zeros() as i32 - 16 - 1;
                if r < -(self.core.sb as i16 as i32) {
                    self.core.sb = (-r) as u16;
                }
                return;
            }
        };
        if or {
            self.core.sr |= res;
        } else {
            self.core.sr = res;
        }
    }

    fn exp_hi(&mut self, xs: i32) -> i32 {
        if xs < 0 {
            self.astat |= SSFLAG;
            (xs as u32).leading_ones() as i32 - 16 - 1
        } else {
            self.astat &= !SSFLAG;
            (xs as u32).leading_zeros() as i32 - 16 - 1
        }
    }

    #[inline(always)]
    fn shift_op(&mut self, op: u32) {
        let sc = self.core.se as i8;
        self.shift(op, sc, true);
    }

    #[inline(always)]
    fn shift_op_imm(&mut self, op: u32) {
        self.shift(op, op as i8, false);
    }

    // -------------------------------------------------------------- interrupts

    fn generate_irq(&mut self, which: usize, indx: u32) -> bool {
        if self.imask & (0x20 >> indx) == 0 {
            return false;
        }
        self.irq_latch[which] = false;
        self.pc_stack_push();
        self.stat_stack_push();
        self.pc = 0x04 + indx * 4;
        self.idle = false;
        if self.icntl & 0x10 != 0 {
            self.imask &= !(0x3f >> indx);
        } else {
            self.imask &= !0x3f;
        }
        true
    }

    /// MAME adsp2101_device::check_irqs.
    pub fn check_irqs(&mut self) {
        let level = |s: &Self, bit: u32, line: usize| {
            if s.icntl & bit != 0 { s.irq_latch[line] } else { s.irq_state[line] }
        };
        if level(self, 4, IRQ2) && self.generate_irq(IRQ2, 0) {
            return;
        }
        if self.irq_latch[SPORT0_TX] && self.generate_irq(SPORT0_TX, 1) {
            return;
        }
        if self.irq_latch[SPORT0_RX] && self.generate_irq(SPORT0_RX, 2) {
            return;
        }
        if level(self, 2, IRQ1) && self.generate_irq(IRQ1, 3) {
            return;
        }
        if level(self, 1, IRQ0) && self.generate_irq(IRQ0, 4) {
            return;
        }
        if self.irq_latch[TIMER] {
            self.generate_irq(TIMER, 5);
        }
    }

    /// Take the interrupt with vector index `indx` (vector 4 + 4 * indx), as a
    /// lockstep check does when MAME took one.
    pub fn force_irq(&mut self, indx: u32) -> bool {
        const LINES: [usize; 6] = [IRQ2, SPORT0_TX, SPORT0_RX, IRQ1, IRQ0, TIMER];
        self.generate_irq(LINES[indx as usize], indx)
    }

    fn key(&self) -> Key {
        Key {
            regs: [
                self.pc,
                self.ppc,
                self.loop_addr,
                self.loop_condition,
                self.cntr,
                self.astat,
                self.sstat,
                self.mstat,
                self.mstat_prev,
                self.astat_clear,
                self.imask,
                self.icntl,
                self.ifc,
            ],
            core: self.core,
            alt: self.alt,
            i: self.i,
            m: self.m,
            l: self.l,
            base: self.base,
            px: self.px,
            flags: [self.flagout, self.flagin, self.fl0, self.fl1, self.fl2],
            loop_stack: self.loop_stack,
            cntr_stack: self.cntr_stack,
            pc_stack: self.pc_stack,
            stat_stack: self.stat_stack,
            sps: [self.pc_sp, self.cntr_sp, self.stat_sp, self.loop_sp],
            irq: {
                let mut a = [false; 12];
                a[..6].copy_from_slice(&self.irq_state);
                a[6..].copy_from_slice(&self.irq_latch);
                a
            },
        }
    }

    // --------------------------------------------------------------- execution

    /// One MAME timeslice of `cycles` cycles (execute_run): interrupts are
    /// checked as it starts, then instructions run until the cycles are
    /// spent (a busy loop or IDLE spends the rest). After each instruction,
    /// `after(cpu, bus)` handles what it did (`events`, board work) and
    /// returns true if that aborts the slice (MAME abort_timeslice: the
    /// remaining cycles are dropped). Returns the cycles used, as MAME
    /// counts them; `cycles` advances by that much.
    pub fn run_slice<B: Bus, F: FnMut(&mut Self, &mut B) -> bool>(&mut self, bus: &mut B, cycles: i32, mut after: F) -> i32 {
        self.icount = cycles;
        self.check_irqs();
        let start = self.cycles;
        let mut stolen = 0;
        // The last arrival at a short backward jump's target: state, bus
        // effects count, cycle count; and whether an event happened since.
        let mut spin: Option<(Key, u64, u64)> = None;
        let mut event = false;
        loop {
            // A recompiled block runs instructions for as long as each one
            // needs none of the handling below (see `Bus::run_block`), and
            // leaves the last one it ran for it.
            if !bus.run_block(self) {
                bus.clock(self.cycles);
                self.jumped_back = false;
                self.step(bus);
            }
            event |= !self.events.is_empty();
            if self.jumped_back {
                if let Some(fx) = bus.effects() {
                    let key = self.key();
                    // `cycles` counts up to the instruction just run.
                    let now = self.cycles + 1;
                    match spin {
                        Some((k, f, c)) if !event && k == key && f == fx => {
                            // One whole iteration changed nothing (no state,
                            // no effects, no events), and interrupts are not
                            // checked inside a slice: every further iteration
                            // is the same. Skip the whole ones that fit; the
                            // rest of the slice runs normally.
                            let period = (now - c) as i32;
                            let left = self.icount - 1;
                            if period > 0 && left >= period {
                                let skip = left / period * period;
                                self.icount -= skip;
                                self.cycles += skip as u64;
                            }
                            spin = None;
                        }
                        _ => spin = Some((key, fx, now)),
                    }
                    event = false;
                }
            }
            if after(self, bus) && self.icount > 0 {
                stolen = self.icount;
                self.icount = 0;
            }
            self.icount -= 1;
            self.cycles += 1;
            if self.icount <= 0 {
                break;
            }
        }
        let used = cycles - self.icount - stolen;
        self.cycles = start + used as u64;
        used
    }

    /// The PC is at the end of the innermost DO loop (out of line: it is
    /// rare, and `exec` is inlined into every recompiled instruction).
    #[cold]
    #[inline(never)]
    fn loop_end(&mut self) {
        if self.condition(self.loop_condition) {
            // condition not met, keep looping
            self.pc = self.pc_stack_top();
        } else {
            self.loop_stack_pop();
            self.pc_stack_pop_val();
            self.pc += 1;
        }
    }

    /// One instruction (no interrupt check, cycle counters untouched).
    pub fn step<B: Bus>(&mut self, bus: &mut B) {
        self.ppc = self.pc;
        let op = bus.program_read(self.pc & 0x3fff);
        self.exec(bus, op);
    }

    /// Execute `op`, fetched from `ppc` (= `pc`). Inlined, so recompiled
    /// code that passes a constant gets only that instruction's work.
    #[inline(always)]
    pub fn exec<B: Bus>(&mut self, bus: &mut B, op: u32) {
        if self.pc != self.loop_addr {
            self.pc += 1;
        } else {
            self.loop_end();
        }

        match bits(op, 16, 8) {
            0x00 | 0x01 | 0x08 => {} // NOP; IO (2181 only); reserved
            0x02 => {
                if op & 0x8000 != 0 {
                    // IDLE
                    self.idle = true;
                    self.icount = 0;
                } else if self.condition(bits(op, 0, 4)) {
                    let b = |n: u32| op >> n & 1 != 0;
                    if b(5) {
                        self.flagout = 0;
                    }
                    if b(4) {
                        self.flagout ^= 1;
                    }
                    if b(7) {
                        self.fl0 = 0;
                    }
                    if b(6) {
                        self.fl0 ^= 1;
                    }
                    if b(9) {
                        self.fl1 = 0;
                    }
                    if b(8) {
                        self.fl1 ^= 1;
                    }
                    if b(11) {
                        self.fl2 = 0;
                    }
                    if b(10) {
                        self.fl2 ^= 1;
                    }
                }
            }
            0x03 => {
                // call or jump on flag in
                if if op & 2 != 0 { self.flagin != 0 } else { self.flagin == 0 } {
                    if op & 1 != 0 {
                        self.pc_stack_push();
                    }
                    self.pc = bits(op, 4, 12) | bits(op, 2, 2) << 12;
                }
            }
            0x04 => {
                // stack control
                if op & 0x10 != 0 {
                    self.pc_stack_pop_val();
                }
                if op & 0x08 != 0 {
                    self.loop_stack_pop();
                }
                if op & 0x04 != 0 {
                    self.cntr_stack_pop();
                }
                if op & 0x02 != 0 {
                    if op & 0x01 != 0 {
                        self.stat_stack_pop();
                    } else {
                        self.stat_stack_push();
                    }
                }
            }
            0x05 => {
                // saturate MR
                if self.astat & MVFLAG != 0 {
                    let c = &mut self.core;
                    if c.mr2() & 0x80 != 0 {
                        c.set_mr(2, 0xffff);
                        c.set_mr(1, 0x8000);
                        c.set_mr(0, 0x0000);
                    } else {
                        c.set_mr(2, 0x0000);
                        c.set_mr(1, 0x7fff);
                        c.set_mr(0, 0xffff);
                    }
                }
            }
            0x06 => {
                // DIVS
                let x = self.core.alu_x(bits(op, 8, 3)) as u32;
                let y = self.core.alu_y(bits(op, 11, 2)) as u32;
                let temp = x ^ y;
                self.astat = (self.astat & !QFLAG) | ((temp >> 10) & QFLAG);
                self.core.af = ((y << 1) | (self.core.ay0 as u32 >> 15)) as u16;
                self.core.ay0 = ((self.core.ay0 as u32) << 1 | (temp >> 15)) as u16;
            }
            0x07 => {
                // DIVQ
                let x = self.core.alu_x(bits(op, 8, 3)) as i32;
                let af = self.core.af as i32;
                let res = if self.astat & QFLAG != 0 { af + x } else { af - x };
                let temp = (res ^ x) as u32;
                self.astat = (self.astat & !QFLAG) | ((temp >> 10) & QFLAG);
                self.core.af = ((res << 1) as u32 | (self.core.ay0 as u32 >> 15)) as u16;
                self.core.ay0 = ((self.core.ay0 as u32) << 1 | ((!temp >> 15) & 1)) as u16;
            }
            0x09 => {
                // modify address register
                let t = bits(op, 2, 3);
                self.modify_address(t as usize, ((t & 4) | (op & 3)) as usize);
            }
            0x0a => {
                // conditional return
                if self.condition(bits(op, 0, 4)) {
                    self.pc_stack_pop();
                    if op & 0x10 != 0 {
                        self.stat_stack_pop();
                    }
                }
            }
            0x0b => {
                // conditional jump (indirect)
                if self.condition(bits(op, 0, 4)) {
                    if op & 0x10 != 0 {
                        self.pc_stack_push();
                    }
                    self.pc = self.i[4 + bits(op, 6, 2) as usize] & 0x3fff;
                }
            }
            0x0c => {
                // mode control
                let set = |m: u32, en: u32, on: u32, flag: u32| {
                    if op >> en & 1 != 0 {
                        if op >> on & 1 != 0 { m | flag } else { m & !flag }
                    } else {
                        m
                    }
                };
                let mut m = self.mstat;
                m = set(m, 3, 2, MSTAT_GOMODE);
                m = set(m, 13, 12, MSTAT_INTEGER);
                m = set(m, 15, 14, MSTAT_TIMER);
                m = set(m, 5, 4, MSTAT_BANK);
                m = set(m, 7, 6, MSTAT_REVERSE);
                m = set(m, 9, 8, MSTAT_STICKYV);
                m = set(m, 11, 10, MSTAT_SATURATE);
                self.mstat = m;
                self.update_mstat();
            }
            0x0d => {
                // internal data move
                let src = bits(op, 0, 4);
                let v = match bits(op, 8, 2) {
                    0 => self.read_reg0(src),
                    1 => self.read_reg1(src),
                    2 => self.read_reg2(src),
                    _ => self.read_reg3(src),
                };
                let dst = bits(op, 4, 4);
                match bits(op, 10, 2) {
                    0 => self.write_reg0(dst, v),
                    1 => self.write_reg1(dst, v),
                    2 => self.write_reg2(dst, v),
                    _ => self.write_reg3(dst, v),
                }
            }
            0x0e => {
                if self.condition(bits(op, 0, 4)) {
                    self.shift_op(op);
                }
            }
            0x0f => self.shift_op_imm(op),
            0x10 => {
                self.shift_op(op);
                let t = self.read_reg0(bits(op, 0, 4));
                self.write_reg0(bits(op, 4, 4), t);
            }
            0x11 => {
                if op & 0x8000 != 0 {
                    let v = self.read_reg0(bits(op, 4, 4));
                    self.pgm_write_dag2(bus, op, v);
                    self.shift_op(op);
                } else {
                    self.shift_op(op);
                    let v = self.pgm_read_dag2(bus, op);
                    self.write_reg0(bits(op, 4, 4), v);
                }
            }
            0x12 => {
                if op & 0x8000 != 0 {
                    let v = self.read_reg0(bits(op, 4, 4));
                    self.data_write_dag1(bus, op, v);
                    self.shift_op(op);
                } else {
                    self.shift_op(op);
                    let v = self.data_read_dag1(bus, op);
                    self.write_reg0(bits(op, 4, 4), v);
                }
            }
            0x13 => {
                if op & 0x8000 != 0 {
                    let v = self.read_reg0(bits(op, 4, 4));
                    self.data_write_dag2(bus, op, v);
                    self.shift_op(op);
                } else {
                    self.shift_op(op);
                    let v = self.data_read_dag2(bus, op);
                    self.write_reg0(bits(op, 4, 4), v);
                }
            }
            0x14..=0x17 => {
                // do until
                self.loop_stack_push(op & 0x3ffff);
                self.pc_stack_push();
            }
            0x18..=0x1b => {
                // conditional jump (immediate)
                if self.condition(bits(op, 0, 4)) {
                    self.pc = bits(op, 4, 14);
                    if self.pc == self.ppc {
                        self.icount = 0;
                    } else if self.pc < self.ppc && self.ppc - self.pc < 16 {
                        self.jumped_back = true;
                    }
                }
            }
            0x1c..=0x1f => {
                // conditional call (immediate)
                if self.condition(bits(op, 0, 4)) {
                    self.pc_stack_push();
                    self.pc = bits(op, 4, 14);
                }
            }
            0x20 | 0x21 => {
                if self.condition(bits(op, 0, 4)) {
                    self.mac_op_mr(op);
                }
            }
            0x22 | 0x23 => {
                if self.condition(bits(op, 0, 4)) {
                    self.alu_op_ar(op);
                }
            }
            0x24 | 0x25 => {
                if self.condition(bits(op, 0, 4)) {
                    self.mac_op_mf(op);
                }
            }
            0x26 | 0x27 => {
                if self.condition(bits(op, 0, 4)) {
                    self.alu_op_af(op);
                }
            }
            0x28..=0x2f => {
                // ALU/MAC with internal data register move
                let t = self.read_reg0(bits(op, 0, 4));
                self.compute(op);
                self.write_reg0(bits(op, 4, 4), t);
            }
            0x30..=0x33 => self.write_reg0(bits(op, 0, 4), sext((op >> 4) as i32, 14)),
            0x34..=0x37 => self.write_reg1(bits(op, 0, 4), sext((op >> 4) as i32, 14)),
            0x38..=0x3b => self.write_reg2(bits(op, 0, 4), sext((op >> 4) as i32, 14)),
            0x3c..=0x3f => self.write_reg3(bits(op, 0, 4), sext((op >> 4) as i32, 14)),
            0x40..=0x4f => self.write_reg0(bits(op, 0, 4), bits(op, 4, 16) as i32),
            0x50..=0x57 => {
                // ALU/MAC with pgm memory read
                self.compute(op);
                let v = self.pgm_read_dag2(bus, op);
                self.write_reg0(bits(op, 4, 4), v);
            }
            0x58..=0x5f => {
                // ALU/MAC with pgm memory write
                let v = self.read_reg0(bits(op, 4, 4));
                self.pgm_write_dag2(bus, op, v);
                self.compute(op);
            }
            0x60..=0x67 => {
                // ALU/MAC with data memory read DAG1
                self.compute(op);
                let v = self.data_read_dag1(bus, op);
                self.write_reg0(bits(op, 4, 4), v);
            }
            0x68..=0x6f => {
                let v = self.read_reg0(bits(op, 4, 4));
                self.data_write_dag1(bus, op, v);
                self.compute(op);
            }
            0x70..=0x77 => {
                self.compute(op);
                let v = self.data_read_dag2(bus, op);
                self.write_reg0(bits(op, 4, 4), v);
            }
            0x78..=0x7f => {
                let v = self.read_reg0(bits(op, 4, 4));
                self.data_write_dag2(bus, op, v);
                self.compute(op);
            }
            0x80..=0x8f => {
                // read data memory (immediate address)
                let v = bus.data_read(bits(op, 4, 14)) as i32;
                let r = bits(op, 0, 4);
                match bits(op, 18, 2) {
                    0 => self.write_reg0(r, v),
                    1 => self.write_reg1(r, v),
                    2 => self.write_reg2(r, v),
                    _ => self.write_reg3(r, v),
                }
            }
            0x90..=0x9f => {
                // write data memory (immediate address)
                let r = bits(op, 0, 4);
                let v = match bits(op, 18, 2) {
                    0 => self.read_reg0(r),
                    1 => self.read_reg1(r),
                    2 => self.read_reg2(r),
                    _ => self.read_reg3(r),
                };
                bus.data_write(bits(op, 4, 14), v as u16);
            }
            0xa0..=0xaf => self.data_write_dag1(bus, op, bits(op, 4, 16) as i32),
            0xb0..=0xbf => self.data_write_dag2(bus, op, bits(op, 4, 16) as i32),
            _ => {
                // 0xc0-0xff: ALU/MAC with data read (DAG1) and pgm read (DAG2)
                if op & 0x20000 != 0 {
                    self.alu_op_ar(op);
                } else {
                    self.mac_op_mr(op);
                }
                let d = self.data_read_dag1(bus, op) as u16;
                let p = self.pgm_read_dag2(bus, op >> 4) as u16;
                let c = &mut self.core;
                match bits(op, 18, 2) {
                    0 => c.ax0 = d,
                    1 => c.ax1 = d,
                    2 => c.mx0 = d,
                    _ => c.mx1 = d,
                }
                match bits(op, 20, 2) {
                    0 => c.ay0 = p,
                    1 => c.ay1 = p,
                    2 => c.my0 = p,
                    _ => c.my1 = p,
                }
            }
        }
    }

    /// The ALU/MAC part of a multifunction instruction: bits 17-18 of the
    /// opcode select MAC to MR, ALU to AR, MAC to MF, ALU to AF.
    #[inline(always)]
    fn compute(&mut self, op: u32) {
        match bits(op, 17, 2) {
            0 => self.mac_op_mr(op),
            1 => self.alu_op_ar(op),
            2 => self.mac_op_mf(op),
            _ => self.alu_op_af(op),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mem {
        pm: Vec<u32>,
        dm: Vec<u16>,
    }

    impl Bus for Mem {
        fn data_read(&mut self, a: u32) -> u16 {
            self.dm[a as usize & 0x3fff]
        }
        fn data_write(&mut self, a: u32, d: u16) {
            self.dm[a as usize & 0x3fff] = d;
        }
        fn program_read(&mut self, a: u32) -> u32 {
            self.pm[a as usize & 0x3fff]
        }
        fn program_write(&mut self, a: u32, d: u32) {
            self.pm[a as usize & 0x3fff] = d;
        }
    }

    fn run(prog: &[u32], n: usize) -> Adsp {
        let mut m = Mem { pm: vec![0; 0x4000], dm: vec![0; 0x4000] };
        m.pm[..prog.len()].copy_from_slice(prog);
        let mut cpu = Adsp::new();
        cpu.reset();
        for _ in 0..n {
            cpu.step(&mut m);
        }
        cpu
    }

    #[test]
    fn reverse_table_matches_mame() {
        let cpu = Adsp::new();
        // MAME: bit k of i goes to bit 13-k.
        for i in [0u32, 1, 2, 0x2000, 0x1234, 0x3fff] {
            let mut want = 0;
            for k in 0..14 {
                if i >> k & 1 != 0 {
                    want |= 1 << (13 - k);
                }
            }
            assert_eq!(cpu.reverse_table[i as usize] as u32, want, "{i:x}");
        }
    }

    #[test]
    fn load_and_add() {
        // AX0 = 0x1234; AY0 = 0x0001; AR = AX0 + AY0
        let ax0 = 0x40_0000 | 0x1234 << 4;
        let ay0 = 0x40_0000 | 0x0001 << 4 | 4;
        // 0x22: conditional ALU to AR, cond 15 (always), func 3 (X+Y), x=0 (AX0), y=0 (AY0)
        let add = 0x22_0000 | 3 << 13 | 0xf;
        let cpu = run(&[ax0, ay0, add], 3);
        assert_eq!(cpu.core.ar, 0x1235);
        assert_eq!(cpu.astat & 0xf, 0);
    }

    #[test]
    fn multiply_fractional() {
        // MX0 = 0x4000 (0.5), MY0 = 0x4000; MR = MX0 * MY0 (SS)
        let mx0 = 0x40_0000 | 0x4000 << 4 | 2;
        let my0 = 0x40_0000 | 0x4000 << 4 | 6;
        let mul = 0x20_0000 | 4 << 13 | 0xf;
        let cpu = run(&[mx0, my0, mul], 3);
        assert_eq!(cpu.core.mr, 0x2000_0000); // 0.25 in 1.31
    }
}
