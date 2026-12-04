//! The DCS sound board (MAME dcs_audio_8k_device, rev 1, mame/shared/dcs.cpp):
//! an ADSP-2105 at 10 MHz with 8K words of external program RAM, the sound
//! ROMs banked into data memory, two 16-bit latches to the main CPU, and a
//! DAC fed from a buffer in data memory.
//!
//! Like MAME, the DAC side is high level: when the program starts SPORT1
//! autobuffering, a timer copies each half-buffer of samples out and raises
//! IRQ1 when the buffer wraps.
//!
//! Time is in ADSP cycles (`cpu.cycles`); the main CPU's 6.25 MHz cycles
//! convert with `from_tms`. The board catches up (`run_until`) whenever the
//! main CPU touches it and at the end of each video frame.

use adsp2100::{Adsp, Bus, Event, IRQ1, IRQ2, TIMER};

const OUTPUT_EMPTY: u16 = 0x400;
const INPUT_EMPTY: u16 = 0x800;

// Control registers 3FE0 + n.
const PROG_FLAG_DATA: usize = 5;
const PROG_FLAG_CONTROL: usize = 6;
const S1_AUTOBUF: usize = 15;
const S1_SCLKDIV: usize = 17;
const S1_CONTROL: usize = 18;
const TIMER_SCALE: usize = 27;
const TIMER_COUNT: usize = 28;
const TIMER_PERIOD: usize = 29;
const SYSCONTROL: usize = 31;

/// ADSP cycles per main-CPU cycle: 10 MHz / 6.25 MHz = 8/5.
pub fn from_tms(tms_cycles: u64) -> u64 {
    tms_cycles * 8 / 5
}

/// Main-CPU cycles MAME charges a read of an empty output latch.
pub const EMPTY_READ_STALL: u64 = 4444;

/// What the board asks of the CPU after an instruction.
#[derive(Debug)]
enum Action {
    Irq(usize, bool),
    Reboot,
}

/// Memory, latches and timers: everything but the CPU.
pub struct Board {
    /// Sound ROMs, one byte per 16-bit word (tools/prep_snd.py); a word
    /// reads as FFxxh.
    rom: Vec<u8>,
    internal_pm: Vec<u32>,
    external_pm: Vec<u32>,
    dm: Vec<u16>,
    iram: Vec<u16>,
    pub control: [u16; 32],
    sound_bank: u16,
    pub latch_control: u16,
    pub input_data: u16,
    pub output_data: u16,
    progflags: u16,
    // internal timer (MAME m_timer_*)
    timer_enable: bool,
    timer_ignore: bool,
    timer_start_cycles: u64,
    timer_start_count: u32,
    timer_scale: u32,
    timer_period: u32,
    timers_fired: u32,
    /// Next internal timer interrupt.
    timer_next: Option<u64>,
    now: u64,
    actions: Vec<Action>,
    /// Set by a read of the input latch.
    pub commands_read: u64,
}

pub struct Dcs {
    pub cpu: Adsp,
    pub board: Board,
    /// CPU held in reset (I/O word 1 bit 4 set).
    in_reset: bool,
    // autobuffer (MAME m_size, m_incs, m_ireg, m_ireg_base)
    size: u16,
    incs: u16,
    ireg: usize,
    ireg_base: u16,
    /// Half-buffer timer: next firing and period, in 1/`den` cycles.
    buf_next: Option<u64>,
    buf_period: u64,
    buf_den: u64,
    irq1_clear: Option<u64>,
    /// DAC rate (Hz) and the samples produced since the last `take_samples`.
    pub sample_rate: f64,
    pub samples: Vec<i16>,
    /// Commands from the main CPU (statistics / debugging).
    pub commands: Vec<u16>,
}

impl Board {
    fn bank_base(&self) -> usize {
        let banks = self.rom.len() / 0x1000;
        (self.sound_bank as usize % banks.max(1)) * 0x1000
    }

    fn rom_word(&self, i: usize) -> u16 {
        0xff00 | *self.rom.get(i).unwrap_or(&0xff) as u16
    }

    /// MAME dcs_boot (rev 1): load the boot page of the current data bank.
    fn boot(&mut self) {
        let base = self.bank_base();
        let page: Vec<u8> = (0..0x1000).map(|i| self.rom_word(base + i) as u8).collect();
        let words = Adsp::boot_words(&page);
        self.internal_pm[..words.len()].copy_from_slice(&words);
    }

    fn update_timer_count(&mut self) {
        if !self.timer_enable {
            return;
        }
        let elapsed_cycles = self.now - self.timer_start_cycles;
        let mut elapsed = elapsed_cycles / self.timer_scale as u64;
        if elapsed < self.timer_start_count as u64 + 1 {
            self.timer_start_count -= elapsed as u32;
        } else {
            elapsed -= self.timer_start_count as u64 + 1;
            let periods = elapsed / (self.timer_period as u64 + 1);
            elapsed -= periods * (self.timer_period as u64 + 1);
            self.timer_start_count = self.timer_period.wrapping_sub(elapsed as u32);
        }
        self.control[TIMER_COUNT] = self.timer_start_count as u16;
    }

    fn reset_timer(&mut self) {
        if !self.timer_enable {
            return;
        }
        self.timer_start_cycles = self.now;
        self.timers_fired = 0;
        // MAME: a timer interrupt that only does the DRAM refresh stub is not
        // needed.
        if !self.timer_ignore {
            let p = |a: usize| self.internal_pm[a];
            if p(0x18) == 0x0c0030 && p(0x19) == 0x804828 && p(0x1a) == 0x904828 && p(0x1b) == 0x0c0020 && p(0x1c) == 0x0a001f {
                self.timer_ignore = true;
            }
        }
        if !self.timer_ignore {
            self.timer_next = Some(self.now + self.timer_scale as u64 * (self.timer_start_count as u64 + 1));
        }
    }

    fn timer_enable_changed(&mut self, state: bool) {
        if state {
            self.timer_enable = true;
            self.reset_timer();
        } else {
            self.update_timer_count();
            self.timer_enable = false;
            self.timer_next = None;
        }
    }

    /// MAME internal_timer_callback: returns true (the interrupt fires).
    fn timer_fired(&mut self, now: u64) {
        self.timers_fired += 1;
        let target = self.timer_start_cycles
            + self.timer_scale as u64
                * (self.timer_start_count as u64 + 1 + self.timers_fired as u64 * (self.timer_period as u64 + 1));
        self.timer_next = if !self.timer_ignore && (self.timer_period > 10 || self.timer_scale > 1) {
            Some(target.max(now))
        } else {
            None
        };
    }

    fn control_read(&mut self, n: usize) -> u16 {
        match n {
            PROG_FLAG_DATA => {
                let c = self.control[PROG_FLAG_CONTROL];
                let r = (c & self.control[PROG_FLAG_DATA]) | (self.progflags & !c);
                self.progflags ^= 6;
                r
            }
            TIMER_COUNT => {
                self.update_timer_count();
                self.control[n]
            }
            _ => self.control[n],
        }
    }

    fn control_write(&mut self, n: usize, data: u16) {
        self.control[n] = data;
        match n {
            SYSCONTROL => {
                if data & 0x0200 != 0 {
                    self.actions.push(Action::Reboot);
                }
                // SPORT1 disabled: handled by the owner (stops the DAC)
            }
            TIMER_SCALE => {
                let d = (data as u32 & 0xff) + 1;
                if d != self.timer_scale {
                    self.update_timer_count();
                    self.timer_scale = d;
                    self.reset_timer();
                }
            }
            TIMER_COUNT => {
                self.timer_start_count = data as u32;
                self.reset_timer();
            }
            TIMER_PERIOD => {
                if data as u32 != self.timer_period {
                    self.update_timer_count();
                    self.timer_period = data as u32;
                    self.reset_timer();
                }
            }
            _ => {}
        }
    }

    fn input_latch_read(&mut self) -> u16 {
        // auto-ack: input empty, IRQ2 low
        self.latch_control |= INPUT_EMPTY;
        self.actions.push(Action::Irq(IRQ2, false));
        self.commands_read += 1;
        self.input_data
    }

    fn output_latch_write(&mut self, data: u16) {
        self.output_data = data;
        self.latch_control &= !OUTPUT_EMPTY;
    }
}

impl Bus for Board {
    fn data_read(&mut self, a: u32) -> u16 {
        let a = a as usize & 0x3fff;
        match a {
            0x0000..=0x07ff => self.dm[a],
            0x0800..=0x1fff => (self.external_pm[a - 0x800] >> 8) as u16,
            0x2000..=0x2fff => self.rom_word(self.bank_base() + a - 0x2000),
            0x3400..=0x3403 => self.input_latch_read(),
            0x3800..=0x39ff => self.iram[a - 0x3800],
            0x3fe0..=0x3fff => self.control_read(a - 0x3fe0),
            _ => 0,
        }
    }

    fn data_write(&mut self, a: u32, d: u16) {
        let a = a as usize & 0x3fff;
        match a {
            0x0000..=0x07ff => self.dm[a] = d,
            0x0800..=0x1fff => {
                let w = &mut self.external_pm[a - 0x800];
                *w = (d as u32) << 8 | (*w & 0xff);
            }
            0x3000 => self.sound_bank = d & 0x7ff,
            0x3400..=0x3403 => self.output_latch_write(d),
            0x3800..=0x39ff => self.iram[a - 0x3800] = d,
            0x3fe0..=0x3fff => self.control_write(a - 0x3fe0, d),
            _ => {}
        }
    }

    fn program_read(&mut self, a: u32) -> u32 {
        let a = a as usize & 0x3fff;
        match a {
            0x0000..=0x03ff => self.internal_pm[a],
            0x0800..=0x1fff => self.external_pm[a - 0x800],
            0x3000..=0x3003 => (self.input_latch_read() as u32) << 8,
            _ => 0,
        }
    }

    fn program_write(&mut self, a: u32, d: u32) {
        let a = a as usize & 0x3fff;
        match a {
            0x0000..=0x03ff => self.internal_pm[a] = d,
            0x0800..=0x1fff => self.external_pm[a - 0x800] = d,
            0x3000..=0x3003 => self.output_latch_write((d >> 8) as u16),
            _ => {}
        }
    }

    fn clock(&mut self, cycles: u64) {
        self.now = cycles;
    }

    fn wants_break(&mut self) -> bool {
        !self.actions.is_empty()
    }
}

impl Dcs {
    pub fn new(rom: Vec<u8>) -> Self {
        let board = Board {
            rom,
            internal_pm: vec![0; 0x400],
            external_pm: vec![0; 0x1800],
            dm: vec![0; 0x800],
            iram: vec![0; 0x200],
            control: [0; 32],
            sound_bank: 0,
            latch_control: INPUT_EMPTY | OUTPUT_EMPTY,
            input_data: 0,
            output_data: 0,
            progflags: 0,
            timer_enable: false,
            timer_ignore: false,
            timer_start_cycles: 0,
            timer_start_count: 0,
            timer_scale: 1,
            timer_period: 0,
            timers_fired: 0,
            timer_next: None,
            now: 0,
            actions: vec![],
            commands_read: 0,
        };
        let mut dcs = Dcs {
            cpu: Adsp::new(),
            board,
            in_reset: false,
            size: 0,
            incs: 0,
            ireg: 0,
            ireg_base: 0,
            buf_next: None,
            buf_period: 0,
            buf_den: 1,
            irq1_clear: None,
            sample_rate: 31250.0,
            samples: vec![],
            commands: vec![],
        };
        // MAME machine_reset: reset_w(0), reset_w(1).
        dcs.dcs_reset();
        dcs.cpu.reset();
        dcs
    }

    /// MAME dcs_reset (rev 1).
    fn dcs_reset(&mut self) {
        let b = &mut self.board;
        b.sound_bank = 0;
        self.size = 0;
        self.incs = 0;
        self.ireg = 0;
        b.control = [0; 32];
        for line in [adsp2100::IRQ0, IRQ1, IRQ2] {
            self.cpu.set_input(line, false);
        }
        b.latch_control = INPUT_EMPTY | OUTPUT_EMPTY;
        b.boot();
        b.timer_ignore = false;
        b.timer_enable = false;
        b.timer_scale = 1;
        b.timer_next = None;
    }

    // ------------------------------------------------------------ host side

    /// I/O word 1 bit 4: the sound CPU is held in reset while it is set.
    pub fn reset_line(&mut self, held: bool, tms_now: u64) {
        self.run_until(tms_now);
        if held {
            self.dcs_reset();
            self.in_reset = true;
        } else if self.in_reset {
            self.in_reset = false;
            self.cpu.reset();
        }
    }

    /// The main CPU writes a byte (MAME data_w via dcs_delayed_data_w).
    pub fn write(&mut self, data: u16, tms_now: u64) {
        self.run_until(tms_now);
        self.commands.push(data);
        self.cpu.set_input(IRQ2, true);
        self.board.latch_control &= !INPUT_EMPTY;
        self.board.input_data = data;
    }

    /// The main CPU reads the output latch; also returns whether it was empty.
    pub fn read(&mut self, tms_now: u64) -> (u16, bool) {
        self.run_until(tms_now);
        let empty = self.board.latch_control & OUTPUT_EMPTY != 0;
        self.board.latch_control |= OUTPUT_EMPTY;
        (self.board.output_data, empty)
    }

    /// Latch status (bit 11: input empty, bit 10: output empty).
    pub fn control(&mut self, tms_now: u64) -> u16 {
        self.run_until(tms_now);
        self.board.latch_control
    }

    // ----------------------------------------------------------- scheduling

    /// The board's next timer (ps), for the scheduler: internal timer,
    /// half-buffer timer, IRQ1 pulse end.
    pub fn next_timer_ps(&self) -> u64 {
        const PS: u64 = 100_000;
        [self.board.timer_next.map(|c| c * PS), self.buf_next.map(|t| (t * PS).div_ceil(self.buf_den)), self.irq1_clear.map(|c| c * PS)]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(u64::MAX)
    }

    /// Run to time `t` (ps).
    pub fn run_to_ps(&mut self, t: u64) {
        let target = t / 100_000;
        self.run_until_adsp(target);
        // timers due at the slice end fire now (MAME: after the slice)
        while self.cpu.cycles >= target && self.fire_timers(self.cpu.cycles) {}
    }

    /// Run the sound CPU and the board's timers up to main-CPU cycle `tms_now`.
    pub fn run_until(&mut self, tms_now: u64) {
        self.run_until_adsp(from_tms(tms_now));
    }

    fn run_until_adsp(&mut self, target: u64) {
        while self.cpu.cycles < target {
            let now = self.cpu.cycles;
            if self.fire_timers(now) {
                continue;
            }
            let next = [Some(target), self.board.timer_next, self.buf_next.map(|t| t.div_ceil(self.buf_den)), self.irq1_clear]
                .into_iter()
                .flatten()
                .min()
                .unwrap();
            if self.in_reset {
                self.cpu.cycles = next;
                continue;
            }
            let slice = (next - now).min(i32::MAX as u64) as i32;
            self.cpu.run(&mut self.board, slice, true);
            self.after_instruction();
        }
    }

    /// Fire any timer due at `now`; returns true if one did.
    fn fire_timers(&mut self, now: u64) -> bool {
        let mut fired = false;
        if self.irq1_clear.is_some_and(|t| t <= now) {
            self.irq1_clear = None;
            self.cpu.set_input(IRQ1, false);
            fired = true;
        }
        if self.board.timer_next.is_some_and(|t| t <= now) {
            self.board.timer_fired(now);
            // edge triggered
            self.cpu.set_input(TIMER, true);
            self.cpu.set_input(TIMER, false);
            fired = true;
        }
        if self.buf_next.is_some_and(|t| t <= now * self.buf_den) {
            self.buf_next = Some(self.buf_next.unwrap() + self.buf_period);
            self.dcs_irq(now);
            fired = true;
        }
        fired
    }

    /// Handle what the last instruction asked of the board.
    fn after_instruction(&mut self) {
        for (t, e) in std::mem::take(&mut self.cpu.events) {
            self.board.now = t;
            match e {
                Event::TimerEnable(on) => self.board.timer_enable_changed(on),
                Event::SportTx(port, _) => self.sound_tx(port, t),
            }
        }
        for a in std::mem::take(&mut self.board.actions) {
            match a {
                Action::Irq(line, state) => self.cpu.set_input(line, state),
                Action::Reboot => {
                    self.cpu.reset();
                    self.board.boot();
                    self.board.control[SYSCONTROL] = 0;
                }
            }
        }
        // SPORT1 or its autobuffering turned off: stop the DAC.
        let b = &self.board;
        if self.buf_next.is_some() && (b.control[SYSCONTROL] & 0x0800 == 0 || b.control[S1_AUTOBUF] & 0x0002 == 0) {
            self.buf_next = None;
        }
    }

    /// MAME sound_tx_callback: a write to TX1 starts autobuffered output.
    fn sound_tx(&mut self, port: u8, now: u64) {
        let c = self.board.control;
        if port == 1 && c[SYSCONTROL] & 0x0800 != 0 && c[S1_AUTOBUF] & 0x0002 != 0 {
            self.ireg = (c[S1_AUTOBUF] as usize >> 9) & 7;
            let mreg = ((c[S1_AUTOBUF] as usize >> 7) & 3) | (self.ireg & 4);
            let source = self.cpu.i[self.ireg] as u16 & !0xf;
            self.incs = self.cpu.m[mreg] as u16;
            self.size = self.cpu.l[self.ireg] as u16;
            self.cpu.set_i(self.ireg, source as u32);
            self.ireg_base = source;
            self.recompute_sample_rate(now);
        } else if port == 1 {
            self.buf_next = None;
        }
    }

    /// MAME recompute_sample_rate, in ADSP cycles: a sample every
    /// `cycles_per_sample`; the timer fires every half buffer.
    fn recompute_sample_rate(&mut self, now: u64) {
        let c = self.board.control;
        let cycles_per_sample: u64 = if c[S1_CONTROL] & 0x4000 != 0 {
            2 * (c[S1_SCLKDIV] as u64 + 1) * 16
        } else {
            320 // external 31.25 kHz clock
        };
        self.sample_rate = 10e6 / cycles_per_sample as f64;
        if self.incs != 0 {
            self.buf_den = 2 * self.incs as u64;
            self.buf_period = cycles_per_sample * self.size as u64;
            self.buf_next = Some(now * self.buf_den + self.buf_period);
        }
    }

    /// MAME dcs_irq: copy half a buffer to the DAC; at the end of the
    /// buffer, wrap and raise IRQ1.
    fn dcs_irq(&mut self, now: u64) {
        let mut reg = self.cpu.i[self.ireg] as i32;
        let incs = self.incs as i32;
        let count = self.size as i32 / (2 * if incs != 0 { incs } else { 1 });
        for _ in 0..count {
            let s = self.board.data_read(reg as u32 & 0x3fff) as i16;
            self.samples.push(s);
            reg += incs;
        }
        self.ireg_base = self.cpu.base[self.ireg] as u16;
        if reg >= self.ireg_base as i32 + self.size as i32 {
            reg = self.ireg_base as i32;
            self.cpu.set_input(IRQ1, true);
            self.irq1_clear = Some(now + 1);
        }
        self.cpu.set_i(self.ireg, reg as u32);
    }
}
