//! PIC16C57 interpreter.
//!
//! A port of MAME's PIC16C5x core (src/devices/cpu/pic16c5x, BSD-3-Clause,
//! Tony La Porta), PIC16C57 paths only: 2K words of program, 128 bytes of
//! register file in four banks, three ports. Timer 0, the prescaler and the
//! watchdog follow MAME exactly, including its quirks (a write to PCL costs a
//! cycle, a skipped instruction is counted in the skipping one).
//!
//! The clock is divided by 4: at 4 MHz an instruction cycle is 1 us. `run`
//! behaves like MAME's `execute_run`: it executes whole instructions until the
//! cycle budget is used up and may overshoot by one cycle.

/// The pins the program reads and writes. Ports are 0 = A, 1 = B, 2 = C.
pub trait Ports {
    /// Pin levels of a port (only the bits set as inputs are used).
    fn read(&mut self, port: usize) -> u8;
    /// A port write: `data` is already masked to the output bits, `mask`.
    fn write(&mut self, port: usize, data: u8, mask: u8);
    /// After a port read: the register file address and the value the
    /// program got (for tracing).
    fn read_done(&mut self, _addr: u8, _value: u8) {}
    /// Before each instruction: cycles executed so far (for tracing).
    fn clock(&mut self, _cycles: u64) {}
    /// True if `clock` or `read_done` record anything: `run` then executes
    /// every instruction instead of skipping idle loops.
    fn traced(&self) -> bool {
        false
    }
}

/// The state an idle-loop iteration must leave as it found it (`run`):
/// everything but the cycle count and, while Timer 0 counts instruction
/// cycles, the timer and its prescaler.
#[derive(PartialEq)]
struct Key {
    pc: u16,
    w: u8,
    option: u8,
    alu: u8,
    wdt: u16,
    status: u8,
    fsr: u8,
    port_data: [u8; 3],
    port_tris: [u8; 3],
    stack: [u16; 2],
    opcode: u16,
    delay_timer: i32,
    rtcc: bool,
    count_cycles: u8,
    config: u16,
    temp_config: u16,
    ram: [u8; 128],
    tmr0: Option<u8>,
    prescaler: Option<u16>,
}

const PA_REG: u8 = 0xe0;
const TO_FLAG: u8 = 0x10;
const PD_FLAG: u8 = 0x08;
const Z_FLAG: u8 = 0x04;
const DC_FLAG: u8 = 0x02;
const C_FLAG: u8 = 0x01;

const T0CS_FLAG: u8 = 0x20;
const T0SE_FLAG: u8 = 0x10;
const PSA_FLAG: u8 = 0x08;
const PS_REG: u8 = 0x07;

const WDTE_FLAG: u16 = 0x04;

const PROGRAM_MASK: u16 = 0x7ff;
const DATA_MASK: u8 = 0x7f;

const PORTA: usize = 0;

pub struct Pic16c57 {
    rom: Vec<u16>,
    ram: [u8; 128],

    pub pc: u16,
    pub prevpc: u16,
    pub w: u8,
    pub option: u8,
    config: u16,
    alu: u8,
    wdt: u16,
    pub tmr0: u8,
    pub status: u8,
    pub fsr: u8,
    pub port_data: [u8; 3],
    pub port_tris: [u8; 3],
    pub stack: [u16; 2],
    prescaler: u16,
    opcode: u16,

    delay_timer: i32,
    temp_config: u16,
    rtcc: bool,
    count_cycles: u8,
    inst_cycles: u8,

    icount: i64,
    /// Timer 0 was read (an idle loop that reads it is not skipped).
    tmr0_read: bool,
    /// Instruction cycles executed since power-on.
    pub cycles: u64,
}

impl Pic16c57 {
    /// `rom` holds the program as 12-bit words (2048 of them).
    pub fn new(rom: &[u16]) -> Self {
        let mut r = rom.to_vec();
        r.resize(PROGRAM_MASK as usize + 1, 0);
        let mut pic = Pic16c57 {
            rom: r,
            ram: [0; 128],
            pc: 0,
            prevpc: 0,
            w: 0,
            option: 0,
            config: 0,
            alu: 0,
            wdt: 0,
            tmr0: 0,
            status: 0,
            fsr: 0,
            port_data: [0; 3],
            port_tris: [0; 3],
            stack: [0; 2],
            prescaler: 0,
            opcode: 0,
            delay_timer: 0,
            temp_config: 0,
            rtcc: false,
            count_cycles: 0,
            tmr0_read: false,
            inst_cycles: 0,
            icount: 0,
            cycles: 0,
        };
        pic.reset();
        pic
    }

    /// MAME's set_config: the CONFIG fuses, applied at the next reset.
    pub fn set_config(&mut self, data: u16) {
        self.temp_config = data;
    }

    fn reset_regs(&mut self) {
        self.config = self.temp_config;
        self.port_tris = [0xff; 3];
        self.option = T0CS_FLAG | T0SE_FLAG | PSA_FLAG | PS_REG;
        self.set_pc(PROGRAM_MASK);
        self.prevpc = self.pc;
        self.prescaler = 0;
        self.delay_timer = 0;
        self.inst_cycles = 0;
        self.count_cycles = 0;
    }

    fn watchdog_reset(&mut self) {
        self.status |= TO_FLAG | PD_FLAG | Z_FLAG | DC_FLAG | C_FLAG;
        self.reset_regs();
    }

    /// Device reset (the MCLR pin).
    pub fn reset(&mut self) {
        self.reset_regs();
        self.status &= !PA_REG;
        self.status |= TO_FLAG | PD_FLAG;
    }

    fn psa(&self) -> bool {
        self.option & PSA_FLAG != 0
    }

    fn ps(&self) -> u32 {
        (self.option & PS_REG) as u32
    }

    fn set_pc(&mut self, addr: u16) {
        self.pc = addr & PROGRAM_MASK;
    }

    fn pop_stack(&mut self) -> u16 {
        let data = self.stack[1];
        self.stack[1] = self.stack[0];
        data & PROGRAM_MASK
    }

    fn push_stack(&mut self, data: u16) {
        self.stack[0] = self.stack[1];
        self.stack[1] = data & PROGRAM_MASK;
    }

    fn calc_zero_flag(&mut self) {
        if self.alu == 0 {
            self.status |= Z_FLAG;
        } else {
            self.status &= !Z_FLAG;
        }
    }

    fn calc_add_flags(&mut self, augend: u8) {
        self.calc_zero_flag();
        if augend > self.alu {
            self.status |= C_FLAG;
        } else {
            self.status &= !C_FLAG;
        }
        if augend & 0x0f > self.alu & 0x0f {
            self.status |= DC_FLAG;
        } else {
            self.status &= !DC_FLAG;
        }
    }

    fn calc_sub_flags(&mut self, minuend: u8) {
        self.calc_zero_flag();
        if minuend < self.alu {
            self.status &= !C_FLAG;
        } else {
            self.status |= C_FLAG;
        }
        if minuend & 0x0f < self.alu & 0x0f {
            self.status &= !DC_FLAG;
        } else {
            self.status |= DC_FLAG;
        }
    }

    // ---- register file (MAME ram_7_3ports) ----

    fn bank(&self, addr: u8) -> u8 {
        if addr == 0 {
            self.fsr
        } else {
            addr | (self.fsr & 0x60)
        }
    }

    fn data_read<P: Ports>(&mut self, p: &mut P, addr: u8) -> u8 {
        if addr & 0x10 != 0 {
            return self.ram[addr as usize];
        }
        let v = self.reg_read(p, addr);
        if (5..=7).contains(&(addr & 0x0f)) {
            p.read_done(addr, v);
        }
        v
    }

    fn reg_read<P: Ports>(&mut self, p: &mut P, addr: u8) -> u8 {
        match addr & 0x0f {
            0 => 0,
            1 => {
                self.tmr0_read = true;
                self.tmr0
            }
            2 => self.pc as u8,
            3 => self.status,
            4 => self.fsr | !DATA_MASK,
            5 => {
                let mut data = p.read(PORTA);
                data &= self.port_tris[PORTA];
                data |= !self.port_tris[PORTA] & self.port_data[PORTA];
                data & 0x0f
            }
            n @ (6 | 7) => {
                let port = n as usize - 5;
                let mut data = p.read(port);
                data &= self.port_tris[port];
                data |= !self.port_tris[port] & self.port_data[port];
                data
            }
            n => self.ram[n as usize],
        }
    }

    fn data_write<P: Ports>(&mut self, p: &mut P, addr: u8, data: u8) {
        if addr & 0x10 != 0 {
            self.ram[addr as usize] = data;
            return;
        }
        match addr & 0x0f {
            0 => {}
            1 => {
                self.delay_timer = 2; // timer increment is inhibited for 2 cycles
                if !self.psa() {
                    self.prescaler = 0;
                }
                self.tmr0 = data;
            }
            2 => {
                self.set_pc(((self.status & PA_REG) as u16) << 4 | data as u16);
                self.inst_cycles += 1;
            }
            3 => self.status = (self.status & (TO_FLAG | PD_FLAG)) | (data & !(TO_FLAG | PD_FLAG)),
            4 => self.fsr = data & DATA_MASK,
            5 => {
                let data = data & 0x0f;
                let mask = !self.port_tris[PORTA] & 0x0f;
                p.write(PORTA, data & mask, mask);
                self.port_data[PORTA] = data;
            }
            n @ (6 | 7) => {
                let port = n as usize - 5;
                let mask = !self.port_tris[port];
                p.write(port, data & mask, mask);
                self.port_data[port] = data;
            }
            n => self.ram[n as usize] = data,
        }
    }

    fn get_regfile<P: Ports>(&mut self, p: &mut P, addr: u8) -> u8 {
        let a = self.bank(addr);
        self.data_read(p, a)
    }

    fn store_regfile<P: Ports>(&mut self, p: &mut P, addr: u8, data: u8) {
        let a = self.bank(addr);
        self.data_write(p, a, data);
    }

    fn store_result<P: Ports>(&mut self, p: &mut P, addr: u8, data: u8) {
        if self.opcode & 0x20 != 0 {
            self.store_regfile(p, addr, data);
        } else {
            self.w = data;
        }
    }

    fn skip(&mut self) {
        self.set_pc(self.pc + 1);
        self.inst_cycles += 1; // add NOP cycles
    }

    fn tris<P: Ports>(&mut self, p: &mut P) {
        match self.opcode & 7 {
            5 => {
                if self.port_tris[PORTA] != self.w {
                    self.port_tris[PORTA] = self.w | 0xf0;
                    let mask = !self.port_tris[PORTA] & 0x0f;
                    p.write(PORTA, self.port_data[PORTA] & mask, mask);
                }
            }
            n @ (6 | 7) => {
                let port = n as usize - 5;
                if self.port_tris[port] != self.w {
                    self.port_tris[port] = self.w;
                    let mask = !self.port_tris[port];
                    p.write(port, self.port_data[port] & mask, mask);
                }
            }
            _ => {} // illegal
        }
    }

    /// One instruction (MAME's execute_run loop body).
    fn execute<P: Ports>(&mut self, p: &mut P) {
        p.clock(self.cycles);
        if self.status & PD_FLAG == 0 {
            // sleep mode
            self.count_cycles = 0;
            self.inst_cycles = 1;
        } else {
            self.prevpc = self.pc;
            self.opcode = self.rom[self.pc as usize];
            self.set_pc(self.pc + 1);

            let op = self.opcode;
            let lo = op as u8;
            let addr = lo & 0x1f;
            let bitpos = (lo >> 5) & 7;
            self.inst_cycles = if op & 0xc00 == 0x800 { 2 } else { 1 };

            if op & 0xff0 == 0 {
                match op & 0x0f {
                    0 => {}
                    2 => self.option = self.w & (T0CS_FLAG | T0SE_FLAG | PSA_FLAG | PS_REG),
                    3 => {
                        // SLEEP
                        if self.config & WDTE_FLAG != 0 {
                            self.wdt = 0;
                        }
                        if self.psa() {
                            self.prescaler = 0;
                        }
                        self.status |= TO_FLAG;
                        self.status &= !PD_FLAG;
                    }
                    4 => {
                        // CLRWDT
                        self.wdt = 0;
                        if self.psa() {
                            self.prescaler = 0;
                        }
                        self.status |= TO_FLAG | PD_FLAG;
                    }
                    5..=7 => self.tris(p),
                    _ => {} // illegal
                }
            } else {
                match op >> 6 {
                    // 0x000-0x03F: movwf (0x02x/0x03x); 0x01x is illegal
                    0x00 => {
                        if op & 0x20 != 0 {
                            self.store_regfile(p, addr, self.w);
                        }
                    }
                    0x01 => {
                        // clrw (0x040), illegal (0x05x), clrf (0x06x/0x07x)
                        if op & 0x20 != 0 {
                            self.store_regfile(p, addr, 0);
                            self.status |= Z_FLAG;
                        } else if op & 0x10 == 0 {
                            self.w = 0;
                            self.status |= Z_FLAG;
                        }
                    }
                    0x02 => {
                        // subwf
                        let minuend = self.get_regfile(p, addr);
                        self.alu = minuend.wrapping_sub(self.w);
                        self.store_result(p, addr, self.alu);
                        self.calc_sub_flags(minuend);
                    }
                    0x03 => {
                        // decf
                        self.alu = self.get_regfile(p, addr).wrapping_sub(1);
                        self.store_result(p, addr, self.alu);
                        self.calc_zero_flag();
                    }
                    0x04 => {
                        // iorwf
                        self.alu = self.get_regfile(p, addr) | self.w;
                        self.store_result(p, addr, self.alu);
                        self.calc_zero_flag();
                    }
                    0x05 => {
                        // andwf
                        self.alu = self.get_regfile(p, addr) & self.w;
                        self.store_result(p, addr, self.alu);
                        self.calc_zero_flag();
                    }
                    0x06 => {
                        // xorwf
                        self.alu = self.get_regfile(p, addr) ^ self.w;
                        self.store_result(p, addr, self.alu);
                        self.calc_zero_flag();
                    }
                    0x07 => {
                        // addwf
                        let augend = self.get_regfile(p, addr);
                        self.alu = augend.wrapping_add(self.w);
                        self.store_result(p, addr, self.alu);
                        self.calc_add_flags(augend);
                    }
                    0x08 => {
                        // movf
                        self.alu = self.get_regfile(p, addr);
                        self.store_result(p, addr, self.alu);
                        self.calc_zero_flag();
                    }
                    0x09 => {
                        // comf
                        self.alu = !self.get_regfile(p, addr);
                        self.store_result(p, addr, self.alu);
                        self.calc_zero_flag();
                    }
                    0x0a => {
                        // incf
                        self.alu = self.get_regfile(p, addr).wrapping_add(1);
                        self.store_result(p, addr, self.alu);
                        self.calc_zero_flag();
                    }
                    0x0b => {
                        // decfsz
                        self.alu = self.get_regfile(p, addr).wrapping_sub(1);
                        self.store_result(p, addr, self.alu);
                        if self.alu == 0 {
                            self.skip();
                        }
                    }
                    0x0c => {
                        // rrf
                        self.alu = self.get_regfile(p, addr);
                        let carry = self.alu & 1 != 0;
                        self.alu >>= 1;
                        if self.status & C_FLAG != 0 {
                            self.alu |= 0x80;
                        }
                        self.store_result(p, addr, self.alu);
                        if carry {
                            self.status |= C_FLAG;
                        } else {
                            self.status &= !C_FLAG;
                        }
                    }
                    0x0d => {
                        // rlf
                        self.alu = self.get_regfile(p, addr);
                        let carry = self.alu & 0x80 != 0;
                        self.alu <<= 1;
                        if self.status & C_FLAG != 0 {
                            self.alu |= 1;
                        }
                        self.store_result(p, addr, self.alu);
                        if carry {
                            self.status |= C_FLAG;
                        } else {
                            self.status &= !C_FLAG;
                        }
                    }
                    0x0e => {
                        // swapf
                        let reg = self.get_regfile(p, addr);
                        self.alu = reg.rotate_left(4);
                        self.store_result(p, addr, self.alu);
                    }
                    0x0f => {
                        // incfsz
                        self.alu = self.get_regfile(p, addr).wrapping_add(1);
                        self.store_result(p, addr, self.alu);
                        if self.alu == 0 {
                            self.skip();
                        }
                    }
                    0x10..=0x13 => {
                        // bcf
                        self.alu = self.get_regfile(p, addr) & !(1 << bitpos);
                        self.store_regfile(p, addr, self.alu);
                    }
                    0x14..=0x17 => {
                        // bsf
                        self.alu = self.get_regfile(p, addr) | 1 << bitpos;
                        self.store_regfile(p, addr, self.alu);
                    }
                    0x18..=0x1b => {
                        // btfsc
                        if self.get_regfile(p, addr) >> bitpos & 1 == 0 {
                            self.skip();
                        }
                    }
                    0x1c..=0x1f => {
                        // btfss
                        if self.get_regfile(p, addr) >> bitpos & 1 != 0 {
                            self.skip();
                        }
                    }
                    0x20..=0x23 => {
                        // retlw
                        self.w = lo;
                        let a = self.pop_stack();
                        self.set_pc(a);
                    }
                    0x24..=0x27 => {
                        // call
                        self.push_stack(self.pc);
                        self.set_pc((((self.status & PA_REG) as u16) << 4 | lo as u16) & 0x6ff);
                    }
                    0x28..=0x2f => {
                        // goto
                        self.set_pc(((self.status & PA_REG) as u16) << 4 | (op & 0x1ff));
                    }
                    0x30..=0x33 => self.w = lo,
                    0x34..=0x37 => {
                        self.alu = lo | self.w;
                        self.w = self.alu;
                        self.calc_zero_flag();
                    }
                    0x38..=0x3b => {
                        self.alu = lo & self.w;
                        self.w = self.alu;
                        self.calc_zero_flag();
                    }
                    _ => {
                        self.alu = self.w ^ lo;
                        self.w = self.alu;
                        self.calc_zero_flag();
                    }
                }
            }

            let counts = if self.option & T0CS_FLAG != 0 { self.count_cycles } else { self.inst_cycles };
            self.update_timer(counts as i32);
            self.count_cycles = 0;
        }

        if self.config & WDTE_FLAG != 0 {
            self.update_watchdog(self.inst_cycles as u16);
        }
    }

    fn update_timer(&mut self, mut counts: i32) {
        if self.delay_timer > 0 {
            // timer increment is inhibited
            let dt = self.delay_timer;
            self.delay_timer -= self.inst_cycles as i32;
            counts -= dt;
        }
        if self.delay_timer > 0 || counts <= 0 {
            return;
        }
        if !self.psa() {
            self.prescaler = self.prescaler.wrapping_add(counts as u16);
            let rate = 2u16 << self.ps();
            if self.prescaler >= rate {
                self.tmr0 = self.tmr0.wrapping_add((self.prescaler / rate) as u8);
                self.prescaler %= rate;
            }
        } else {
            self.tmr0 = self.tmr0.wrapping_add(counts as u8);
        }
    }

    fn update_watchdog(&mut self, counts: u16) {
        // MAME counts 18,000 (0x464f) instruction cycles, as if at 4 MHz.
        if self.opcode != 3 && self.opcode != 4 {
            let old = self.wdt;
            self.wdt = self.wdt.wrapping_sub(counts);
            if self.wdt > 0x464f {
                self.wdt = 0x464fu16.wrapping_sub(0xffff - self.wdt);
            }
            if (old != 0 && old < self.wdt) || self.wdt == 0 {
                if self.psa() {
                    self.prescaler += 1;
                    if self.prescaler >= 1 << self.ps() {
                        self.prescaler = 0;
                        self.status &= !TO_FLAG;
                        self.watchdog_reset();
                    }
                } else {
                    self.status &= !TO_FLAG;
                    self.watchdog_reset();
                }
            }
        }
    }

    /// The RTCC/T0CKI pin (counts edges when Timer 0 is in counter mode).
    pub fn set_rtcc(&mut self, state: bool) {
        if self.option & T0CS_FLAG != 0 && state != self.rtcc {
            let t0se = self.option & T0SE_FLAG != 0;
            if (t0se && !state) || (!t0se && state) {
                self.count_cycles = self.count_cycles.wrapping_add(1);
            }
        }
        self.rtcc = state;
    }

    /// Run for `cycles` instruction cycles (MAME's execute_run: whole
    /// instructions until the budget is spent). Returns the cycles used,
    /// which may be one more than asked.
    ///
    /// Idle loops are skipped: the ports' inputs do not change during a run
    /// (the other CPUs run before or after it), so when a short backward
    /// GOTO arrives where it did last time in this run with the same state,
    /// every further iteration would do the same, and the ones that fit in
    /// the budget are accounted at once (cycles, Timer 0), leaving the last
    /// partial one to run.
    pub fn run<P: Ports>(&mut self, p: &mut P, cycles: i64) -> i64 {
        self.icount = cycles;
        let spin = !p.traced();
        let mut last: Option<(Key, u64)> = None;
        loop {
            self.execute(p);
            self.icount -= self.inst_cycles as i64;
            self.cycles += self.inst_cycles as i64 as u64;
            if self.icount <= 0 {
                break;
            }
            if spin
                && self.opcode & 0xe00 == 0xa00
                && self.status & PD_FLAG != 0
                && self.pc < self.prevpc
                && self.prevpc - self.pc < 16
            {
                self.spin(&mut last);
            }
        }
        cycles - self.icount
    }

    fn key(&self, internal: bool) -> Key {
        Key {
            pc: self.pc,
            w: self.w,
            option: self.option,
            alu: self.alu,
            wdt: self.wdt,
            status: self.status,
            fsr: self.fsr,
            port_data: self.port_data,
            port_tris: self.port_tris,
            stack: self.stack,
            opcode: self.opcode,
            delay_timer: self.delay_timer,
            rtcc: self.rtcc,
            count_cycles: self.count_cycles,
            config: self.config,
            temp_config: self.temp_config,
            ram: self.ram,
            tmr0: if internal { None } else { Some(self.tmr0) },
            // With the prescaler on the watchdog, it must not change either.
            prescaler: if internal && !self.psa() { None } else { Some(self.prescaler) },
        }
    }

    /// At an idle-loop candidate's target: skip the whole iterations that
    /// fit in the budget if the last one changed nothing.
    fn spin(&mut self, last: &mut Option<(Key, u64)>) {
        // Timer 0 counting instruction cycles, not inhibited: it advances
        // by the cycles run, which can be done in bulk.
        let internal = self.option & T0CS_FLAG == 0 && self.delay_timer <= 0;
        let key = self.key(internal);
        if let Some((k, c)) = last.as_ref() {
            if *k == key && !self.tmr0_read {
                let d = (self.cycles - c) as i64;
                let n = (self.icount - 1) / d;
                if n > 0 {
                    let total = (n * d) as u64;
                    self.icount -= total as i64;
                    self.cycles += total;
                    if internal {
                        if self.psa() {
                            self.tmr0 = self.tmr0.wrapping_add(total as u8);
                        } else {
                            let rate = 2u64 << self.ps();
                            let t = self.prescaler as u64 + total;
                            self.tmr0 = self.tmr0.wrapping_add((t / rate) as u8);
                            self.prescaler = (t % rate) as u16;
                        }
                    }
                }
            }
        }
        self.tmr0_read = false;
        *last = Some((key, self.cycles));
    }

    /// One instruction; returns its cycles.
    pub fn step<P: Ports>(&mut self, p: &mut P) -> u32 {
        self.execute(p);
        self.cycles += self.inst_cycles as u64;
        self.inst_cycles as u32
    }

    /// Register file contents (for inspection).
    pub fn ram(&self) -> &[u8; 128] {
        &self.ram
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoPorts;
    impl Ports for NoPorts {
        fn read(&mut self, _: usize) -> u8 {
            0
        }
        fn write(&mut self, _: usize, _: u8, _: u8) {}
    }

    #[test]
    fn reset_vector_and_goto() {
        // 7FF: goto 000; 000: movlw 5A; 001: movwf 10; 002: goto 002
        let mut rom = vec![0u16; 2048];
        rom[0x7ff] = 0xa00;
        rom[0] = 0xc5a;
        rom[1] = 0x030;
        rom[2] = 0xa02;
        let mut pic = Pic16c57::new(&rom);
        // reset leaves PA bits clear, so 7FF's goto lands on page 0
        assert_eq!(pic.pc, 0x7ff);
        let used = pic.run(&mut NoPorts, 6);
        assert!(used >= 6);
        assert_eq!(pic.ram()[0x10], 0x5a);
        assert_eq!(pic.pc, 0x002);
    }

    #[test]
    fn subwf_flags() {
        // movlw 3; movwf 10; movlw 5; subwf 10,w -> W = 3-5 = FE, C clear
        let mut rom = vec![0u16; 2048];
        rom[0x7ff] = 0xa00;
        rom[0] = 0xc03;
        rom[1] = 0x030;
        rom[2] = 0xc05;
        rom[3] = 0x090;
        let mut pic = Pic16c57::new(&rom);
        for _ in 0..5 {
            pic.step(&mut NoPorts);
        }
        assert_eq!(pic.w, 0xfe);
        assert_eq!(pic.status & C_FLAG, 0);
    }
}
