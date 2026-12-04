//! The DCS sound board (MAME dcs_audio_8k_device, rev 1, mame/shared/dcs.cpp):
//! an ADSP-2105 at 10 MHz with 8K words of external program RAM, the sound
//! ROMs banked into data memory, two 16-bit latches to the main CPU, and a
//! DAC fed from a buffer in data memory.
//!
//! Like MAME, the DAC side is high level: when the program starts SPORT1
//! autobuffering, a timer copies each half-buffer of samples out and raises
//! IRQ1 when the buffer wraps.
//!
//! Timing is MAME's. The board's timers and its synchronize() callbacks
//! (the latch hand-offs, interrupt and reset line changes) are scheduler
//! timers here too (`Timers`): they fire between timeslices (`fire`), and
//! one set while the sound CPU runs that becomes the scheduler's first
//! timer ends its slice. The sound CPU runs in the scheduler's timeslices
//! (`run_slice`), after the main CPU, checking interrupts as each starts.

use crate::wolfunit::Time;
use adsp2100::{Adsp, Bus, Event, IRQ0, IRQ1, IRQ2, TIMER};

mod adsp_recomp;

/// One ADSP-2105 cycle: 100 ns.
const AS_PER_CYCLE: Time = 100_000_000_000;
/// MAME's add_quantum(500 ns, 5 us) on a command from the main CPU.
pub const BOOST_QUANTUM: Time = 500_000_000_000;
pub const BOOST_TIME: Time = 5_000_000_000_000;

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

/// Main-CPU cycles MAME charges a read of an empty output latch.
pub const EMPTY_READ_STALL: u64 = 4444;

/// The board's scheduler timers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tm {
    /// The ADSP's internal timer (MAME m_internal_timer).
    Internal,
    /// Every half buffer of DAC output (m_reg_timer, periodic).
    Reg,
    /// End of the IRQ1 pulse.
    Irq1End,
    // synchronize() callbacks:
    /// dcs_delayed_data_w: a command from the main CPU lands.
    DataW(u16),
    /// The input latch was read (auto-ack): IRQ2 goes low.
    Irq2Clear,
    /// latch_delayed_w: the output latch fills.
    OutputLatch,
    /// dcs_reset (I/O word 1 bit 4 set).
    DcsReset,
    /// The sound CPU's reset line (true: asserted).
    ResetLine(bool),
    /// SYSCONTROL bit 9: a reset pulse.
    Reboot,
}

impl Tm {
    /// One-instance timers are moved by adjust(); the others are
    /// synchronize()'s anonymous timers.
    fn unique(self) -> bool {
        matches!(self, Tm::Internal | Tm::Reg | Tm::Irq1End)
    }
}

/// The board's part of MAME's timer list: (expiry, insertion order, what).
#[derive(Default)]
struct Timers {
    list: Vec<(Time, u64, Tm)>,
    seq: u64,
    /// While the sound CPU runs: the scheduler's first timer outside the
    /// board. A timer set before it (and before the board's others) ends
    /// the slice (`abort`).
    ext_head: Time,
    abort: bool,
}

impl Timers {
    fn head(&self) -> Time {
        self.list.iter().map(|e| e.0).min().unwrap_or(Time::MAX)
    }

    fn cancel(&mut self, tm: Tm) {
        self.list.retain(|e| e.2 != tm);
    }

    /// MAME timer adjust / synchronize: inserted after any timer expiring
    /// at the same time; if it lands first, the running CPU's slice ends.
    fn set(&mut self, at: Time, tm: Tm) {
        if tm.unique() {
            self.cancel(tm);
        }
        if at < self.ext_head && self.list.iter().all(|e| e.0 > at) {
            self.abort = true;
        }
        self.seq += 1;
        self.list.push((at, self.seq, tm));
    }

    /// The first timer due by `base`.
    fn take_due(&mut self, base: Time) -> Option<(Time, Tm)> {
        let i = (0..self.list.len()).filter(|&i| self.list[i].0 <= base).min_by_key(|&i| (self.list[i].0, self.list[i].1))?;
        let (t, _, tm) = self.list.remove(i);
        Some((t, tm))
    }
}

/// Memory, latches and timers: everything but the CPU.
pub struct Board {
    /// Recompiled sound-CPU code (--recomp), if this build has some.
    rc: Option<adsp_recomp::Recomp>,
    /// A program word some recompiled block was made from was written.
    code_written: bool,
    /// Writes and I/O reads so far (adsp2100::Bus::effects).
    effects: u64,
    /// Sound ROMs, one byte per 16-bit word (tools/prep_snd.py); a word
    /// reads as FFxxh.
    rom: Vec<u8>,
    internal_pm: Vec<u32>,
    external_pm: Vec<u32>,
    dm: Vec<u16>,
    iram: Vec<u16>,
    pub control: [u16; 32],
    sound_bank: u16,
    /// `bank_base()` for the current `sound_bank` (see `set_bank`).
    bank_off: usize,
    pub latch_control: u16,
    pub input_data: u16,
    pub output_data: u16,
    pre_output_data: u16,
    progflags: u16,
    // internal timer (MAME m_timer_*)
    timer_enable: bool,
    timer_ignore: bool,
    timer_start_cycles: u64,
    timer_start_count: u32,
    timer_scale: u32,
    timer_period: u32,
    timers_fired: u32,
    timers: Timers,
    /// Cycle count at the start of the current instruction.
    now: u64,
    /// Set by a read of the input latch.
    pub commands_read: u64,
    /// UMK3_LATCHLOG=FILE: latch accesses with their times, as
    /// tools/dcs_check.sh logs MAME's.
    log: Option<std::io::BufWriter<std::fs::File>>,
}

/// SPORT1 autobuffered output (MAME m_size, m_incs, m_ireg, m_ireg_base).
struct Dac {
    size: u16,
    incs: u16,
    ireg: usize,
    ireg_base: u16,
    /// Half-buffer timer period.
    period: Time,
    /// When output first started (the DAC is silent before).
    started: Option<Time>,
    sample_rate: f64,
    samples: Vec<i16>,
}

pub struct Dcs {
    pub cpu: Adsp,
    pub board: Board,
    dac: Dac,
    /// The sound CPU is held in reset (MAME: suspended, eating cycles).
    suspended: bool,
    /// Commands from the main CPU (statistics / debugging).
    pub commands: Vec<u16>,
    /// Times at which a command's add_quantum() was made (see `fire`).
    pub boosts: Vec<Time>,
    /// UMK3_ADSPPROF: instructions per program address, slices run.
    prof: Option<(Vec<u64>, u64)>,
    /// UMK3_ADSPGEN=DIR: code discovery, and the directory to generate into.
    disc: Option<(adsp_recomp::Discover, String)>,
}

impl Drop for Dcs {
    fn drop(&mut self) {
        if let Some((d, dir)) = &self.disc {
            d.generate(dir);
        }
        if let (Some(rc), Some(_)) = (&self.board.rc, &self.prof) {
            eprintln!("ADSP recompiled: {} block runs, {} interpreted steps", rc.runs, rc.misses);
            rc.report();
        }
        let Some((h, slices)) = &self.prof else { return };
        let total: u64 = h.iter().sum();
        eprintln!("ADSP: {total} instructions in {slices} slices ({:.1} per slice)", total as f64 / *slices as f64);
        if let Some(path) = std::env::var_os("UMK3_ADSPPROF").filter(|p| !p.is_empty() && p != "1") {
            // Program RAM as 24-bit big-endian words, for a disassembler.
            let bytes: Vec<u8> = (0..0x2000usize).flat_map(|a| {
                let w = match a {
                    0..=0x3ff => self.board.internal_pm[a],
                    0x800.. => self.board.external_pm[a - 0x800],
                    _ => 0,
                };
                [(w >> 16) as u8, (w >> 8) as u8, w as u8]
            }).collect();
            let _ = std::fs::write(path, bytes);
        }
        let mut v: Vec<_> = h.iter().enumerate().filter(|x| *x.1 > 0).collect();
        v.sort_by(|a, b| b.1.cmp(a.1));
        let mut acc = 0;
        for (pc, &c) in v.iter().take(40) {
            acc += c;
            eprintln!("  {pc:04X} {c:>11} {:5.1}% {:5.1}%", 100.0 * c as f64 / total as f64, 100.0 * acc as f64 / total as f64);
        }
    }
}

impl Board {
    fn bank_base(&self) -> usize {
        self.bank_off
    }

    fn set_bank(&mut self, d: u16) {
        self.sound_bank = d & 0x7ff;
        let banks = self.rom.len() / 0x1000;
        self.bank_off = (self.sound_bank as usize % banks.max(1)) * 0x1000;
    }

    fn rom_word(&self, i: usize) -> u16 {
        0xff00 | *self.rom.get(i).unwrap_or(&0xff) as u16
    }

    /// The current time, as MAME's scheduler gives it to the running CPU:
    /// the start of its current instruction.
    fn time(&self) -> Time {
        self.now as Time * AS_PER_CYCLE
    }

    fn log(&mut self, what: &str, data: u16, t: Time) {
        if let Some(f) = self.log.as_mut() {
            use std::io::Write;
            let _ = writeln!(f, "{what} {data:04X} {}", mame_time(t));
        }
    }

    /// MAME synchronize(): a timer at the current time.
    fn sync(&mut self, tm: Tm) {
        let t = self.time();
        self.timers.set(t, tm);
    }

    /// MAME dcs_boot (rev 1): load the boot page of the current data bank.
    fn boot(&mut self) {
        let base = self.bank_base();
        let page: Vec<u8> = (0..0x1000).map(|i| self.rom_word(base + i) as u8).collect();
        let words = Adsp::boot_words(&page);
        self.internal_pm[..words.len()].copy_from_slice(&words);
        if let Some(rc) = self.rc.as_mut() {
            rc.wrote_all();
            self.code_written = true;
        }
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
            let t = self.time() + self.timer_scale as Time * (self.timer_start_count as Time + 1) * AS_PER_CYCLE;
            self.timers.set(t, Tm::Internal);
        }
    }

    fn timer_enable_changed(&mut self, state: bool) {
        if state {
            self.timer_enable = true;
            self.reset_timer();
        } else {
            self.update_timer_count();
            self.timer_enable = false;
            self.timers.cancel(Tm::Internal);
        }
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
                    // pulse_input_line(RESET), then boot now
                    self.sync(Tm::Reboot);
                    self.boot();
                    self.control[SYSCONTROL] = 0;
                }
                // SPORT1 disabled: no more DAC output
                if data & 0x0800 == 0 {
                    self.timers.cancel(Tm::Reg);
                }
            }
            S1_AUTOBUF => {
                if data & 0x0002 == 0 {
                    self.timers.cancel(Tm::Reg);
                }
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

    /// MAME input_latch_r with auto-ack: input empty now, IRQ2 low via
    /// synchronize.
    fn input_latch_read(&mut self) -> u16 {
        self.latch_control |= INPUT_EMPTY;
        self.log("ADSP R", self.input_data, self.time());
        self.sync(Tm::Irq2Clear);
        self.commands_read += 1;
        self.input_data
    }

    /// MAME output_latch_w: the latch fills via synchronize.
    fn output_latch_write(&mut self, data: u16) {
        self.pre_output_data = data;
        self.log("ADSP W", data, self.time());
        self.sync(Tm::OutputLatch);
    }
}

impl Board {
    #[inline(never)]
    fn data_read_slow(&mut self, a: usize) -> u16 {
        match a {
            0x0000..=0x07ff => self.dm[a],
            0x0800..=0x1fff => (self.external_pm[a - 0x800] >> 8) as u16,
            0x2000..=0x2fff => self.rom_word(self.bank_base() + a - 0x2000),
            0x3400..=0x3403 => {
                self.effects += 1;
                self.input_latch_read()
            }
            0x3800..=0x39ff => self.iram[a - 0x3800],
            0x3fe0..=0x3fff => {
                self.effects += 1;
                self.control_read(a - 0x3fe0)
            }
            _ => 0,
        }
    }

    /// `effects` is already counted.
    #[inline(never)]
    fn data_write_slow(&mut self, a: usize, d: u16) {
        match a {
            0x0000..=0x07ff => self.dm[a] = d,
            0x0800..=0x1fff => {
                if let Some(rc) = self.rc.as_mut() {
                    self.code_written |= rc.wrote(a);
                }
                let w = &mut self.external_pm[a - 0x800];
                *w = (d as u32) << 8 | (*w & 0xff);
            }
            0x3000 => self.set_bank(d),
            0x3400..=0x3403 => self.output_latch_write(d),
            0x3800..=0x39ff => self.iram[a - 0x3800] = d,
            0x3fe0..=0x3fff => self.control_write(a - 0x3fe0, d),
            _ => {}
        }
    }
}

impl Bus for Board {
    /// Internal data RAM, IRAM and the sound ROM bank inline; the rest in
    /// `data_read_slow`/`data_write_slow`.
    #[inline(always)]
    fn data_read(&mut self, a: u32) -> u16 {
        let a = a as usize & 0x3fff;
        if a < 0x800 {
            return self.dm[a];
        }
        if a.wrapping_sub(0x2000) < 0x1000 {
            return self.rom_word(self.bank_off + a - 0x2000);
        }
        if a.wrapping_sub(0x3800) < 0x200 {
            return self.iram[a - 0x3800];
        }
        self.data_read_slow(a)
    }

    #[inline(always)]
    fn data_write(&mut self, a: u32, d: u16) {
        self.effects += 1;
        let a = a as usize & 0x3fff;
        if a < 0x800 {
            self.dm[a] = d;
        } else if a.wrapping_sub(0x3800) < 0x200 {
            self.iram[a - 0x3800] = d;
        } else {
            self.data_write_slow(a, d);
        }
    }

    #[inline]
    fn program_read(&mut self, a: u32) -> u32 {
        let a = a as usize & 0x3fff;
        match a {
            0x0000..=0x03ff => self.internal_pm[a],
            0x0800..=0x1fff => self.external_pm[a - 0x800],
            0x3000..=0x3003 => {
                self.effects += 1;
                (self.input_latch_read() as u32) << 8
            }
            _ => 0,
        }
    }

    fn program_write(&mut self, a: u32, d: u32) {
        self.effects += 1;
        let a = a as usize & 0x3fff;
        if let Some(rc) = self.rc.as_mut() {
            self.code_written |= rc.wrote(a);
        }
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

    fn effects(&self) -> Option<u64> {
        Some(self.effects)
    }

    #[inline]
    fn run_block(&mut self, cpu: &mut Adsp) -> bool {
        self.run_recomp(cpu)
    }
}

impl Dcs {
    pub fn new(rom: Vec<u8>) -> Self {
        let board = Board {
            rc: None,
            code_written: false,
            effects: 0,
            rom,
            internal_pm: vec![0; 0x400],
            external_pm: vec![0; 0x1800],
            dm: vec![0; 0x800],
            iram: vec![0; 0x200],
            control: [0; 32],
            sound_bank: 0,
            bank_off: 0,
            latch_control: INPUT_EMPTY | OUTPUT_EMPTY,
            input_data: 0,
            output_data: 0,
            pre_output_data: 0,
            progflags: 0,
            timer_enable: false,
            timer_ignore: false,
            timer_start_cycles: 0,
            timer_start_count: 0,
            timer_scale: 1,
            timer_period: 0,
            timers_fired: 0,
            timers: Timers::default(),
            now: 0,
            commands_read: 0,
            log: std::env::var_os("UMK3_LATCHLOG").map(|p| std::io::BufWriter::new(std::fs::File::create(p).expect("UMK3_LATCHLOG"))),
        };
        let dac = Dac { size: 0, incs: 0, ireg: 0, ireg_base: 0, period: 0, started: None, sample_rate: 31250.0, samples: vec![] };
        let mut dcs = Dcs { cpu: Adsp::new(), board, dac, suspended: false, commands: vec![], boosts: vec![],
            prof: std::env::var_os("UMK3_ADSPPROF").map(|_| (vec![0; 0x4000], 0)),
            disc: std::env::var("UMK3_ADSPGEN").ok().map(|d| (adsp_recomp::Discover::new(), d)) };
        // MAME machine_reset: reset_w(0), reset_w(1).
        dcs.dcs_reset();
        dcs.cpu.reset();
        dcs
    }

    /// MAME dcs_reset (rev 1).
    fn dcs_reset(&mut self) {
        let b = &mut self.board;
        b.set_bank(0);
        self.dac.size = 0;
        self.dac.incs = 0;
        self.dac.ireg = 0;
        b.control = [0; 32];
        for line in [IRQ0, IRQ1, IRQ2] {
            self.cpu.set_input(line, false);
        }
        b.latch_control = INPUT_EMPTY | OUTPUT_EMPTY;
        b.boot();
        b.timer_ignore = false;
        b.timer_enable = false;
        b.timer_scale = 1;
        b.timers.cancel(Tm::Internal);
    }

    pub fn sample_rate(&self) -> f64 {
        self.dac.sample_rate
    }

    /// When the DAC first started: it is silent until then.
    pub fn dac_started(&self) -> Option<Time> {
        self.dac.started
    }

    /// The samples produced since the last call.
    pub fn take_samples(&mut self) -> Vec<i16> {
        std::mem::take(&mut self.dac.samples)
    }

    // ------------------------------------------------------------ host side

    /// MAME reset_w, from every write of I/O word 1 at time `at` (the
    /// writing instruction's start): low (bit 4 set) resets the board and
    /// holds the sound CPU in reset; high lets it run. Both synchronize.
    pub fn reset_w(&mut self, state: bool, at: Time) {
        if !state {
            self.board.timers.set(at, Tm::DcsReset);
        }
        self.board.timers.set(at, Tm::ResetLine(!state));
    }

    /// MAME data_w: the command lands via synchronize.
    pub fn data_w(&mut self, data: u16, at: Time) {
        self.board.log("MAIN W", data, at);
        self.board.timers.set(at, Tm::DataW(data));
    }

    /// MAME data_r (auto-ack): the output latch, and whether it was empty
    /// (the reader then loses cycles).
    pub fn data_r(&mut self, at: Time) -> (u16, bool) {
        self.board.log("MAIN R", self.board.output_data, at);
        let empty = self.board.latch_control & OUTPUT_EMPTY != 0;
        self.board.latch_control |= OUTPUT_EMPTY;
        (self.board.output_data, empty)
    }

    /// Latch status (bit 11: input empty, bit 10: output empty).
    pub fn control_r(&self) -> u16 {
        self.board.latch_control
    }

    // ----------------------------------------------------------- scheduling

    /// The board's first timer.
    pub fn head(&self) -> Time {
        self.board.timers.head()
    }

    pub fn suspended(&self) -> bool {
        self.suspended
    }

    /// The sound CPU's part of a MAME timeslice ending at `target`, base
    /// time `base`, the scheduler's first timer outside the board being
    /// `ext_head`. Returns the slice's end: `target`, or earlier if the CPU
    /// ended it early (MAME lowers the target to a CPU's local time).
    pub fn run_slice(&mut self, target: Time, base: Time, ext_head: Time) -> Time {
        let local = self.cpu.cycles as Time * AS_PER_CYCLE;
        if target < local + AS_PER_CYCLE {
            return target;
        }
        let n = ((target - local) / AS_PER_CYCLE).min(i32::MAX as Time) as i32;
        if self.suspended {
            self.cpu.cycles += n as u64;
        } else {
            let Dcs { cpu, board, dac, prof, disc, .. } = self;
            board.timers.ext_head = ext_head;
            board.timers.abort = false;
            if let Some(p) = prof.as_mut() {
                p.1 += 1;
            }
            cpu.run_slice(board, n, |cpu, board| {
                if let Some(p) = prof.as_mut() {
                    p.0[(cpu.ppc & 0x3fff) as usize] += 1;
                }
                if let Some((d, _)) = disc.as_mut() {
                    d.note(cpu, board);
                }
                if !cpu.events.is_empty() {
                    let mut events = std::mem::take(&mut cpu.events);
                    for (t, e) in events.drain(..) {
                        board.now = t;
                        match e {
                            Event::TimerEnable(on) => board.timer_enable_changed(on),
                            Event::SportTx(port, _) => sound_tx(cpu, board, dac, port),
                        }
                    }
                    // Keep the allocation (one event per DAC sample).
                    if cpu.events.is_empty() {
                        cpu.events = events;
                    }
                }
                board.timers.abort
            });
        }
        let local = self.cpu.cycles as Time * AS_PER_CYCLE;
        if local < target {
            local.max(base)
        } else {
            target
        }
    }

    /// The sound CPU's state and a hash of its data memory, for `abcheck`.
    pub fn ab_state(&self) -> String {
        let c = &self.cpu;
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &w in self.board.dm.iter().chain(&self.board.iram) {
            h = (h ^ w as u64).wrapping_mul(0x100_0000_01b3);
        }
        format!(
            "adsp pc={:04X} cyc={} astat={:X} mstat={:X} sstat={:X} cntr={:X} imask={:X} core={:?} alt={:?} i={:X?} m={:?} l={:X?} sps={},{},{},{} dm={h:016X}",
            c.pc, c.cycles, c.astat, c.mstat, c.sstat, c.cntr, c.imask, c.core, c.alt, c.i, c.m, c.l, c.pc_sp, c.cntr_sp, c.stat_sp, c.loop_sp
        )
    }

    /// Use the recompiled sound-CPU code. False if this build has none.
    pub fn enable_recomp(&mut self) -> bool {
        self.board.rc = adsp_recomp::Recomp::new();
        self.board.rc.is_some()
    }

    /// Run the board's timers due by `base` (MAME execute_timers).
    pub fn fire(&mut self, base: Time) {
        while let Some((t, tm)) = self.board.timers.take_due(base) {
            match tm {
                Tm::Internal => {
                    // MAME internal_timer_callback
                    let b = &mut self.board;
                    b.timers_fired += 1;
                    let target = b.timer_start_cycles as i128
                        + b.timer_scale as i128
                            * (b.timer_start_count as i128 + 1 + b.timers_fired as i128 * (b.timer_period as i128 + 1));
                    let delta = (target - self.cpu.cycles as i128).max(0) as Time;
                    if !b.timer_ignore && (b.timer_period > 10 || b.timer_scale > 1) {
                        b.timers.set(t + delta * AS_PER_CYCLE, Tm::Internal);
                    }
                    // edge triggered
                    self.cpu.set_input(TIMER, true);
                    self.cpu.set_input(TIMER, false);
                }
                Tm::Reg => {
                    self.board.timers.set(t + self.dac.period, Tm::Reg);
                    self.dcs_irq();
                }
                Tm::Irq1End => self.cpu.set_input(IRQ1, false),
                Tm::DataW(d) => {
                    self.boosts.push(t);
                    self.cpu.set_input(IRQ2, true);
                    self.board.latch_control &= !INPUT_EMPTY;
                    self.board.input_data = d;
                    self.commands.push(d);
                }
                Tm::Irq2Clear => self.cpu.set_input(IRQ2, false),
                Tm::OutputLatch => {
                    self.board.latch_control &= !OUTPUT_EMPTY;
                    self.board.output_data = self.board.pre_output_data;
                }
                Tm::DcsReset => self.dcs_reset(),
                Tm::ResetLine(true) => self.suspended = true,
                Tm::ResetLine(false) => {
                    if self.suspended {
                        self.suspended = false;
                        self.cpu.reset();
                    }
                }
                Tm::Reboot => {
                    self.suspended = false;
                    self.cpu.reset();
                }
            }
        }
    }

    /// MAME dcs_irq: copy half a buffer to the DAC; at the end of the
    /// buffer, wrap and pulse IRQ1 for a cycle.
    fn dcs_irq(&mut self) {
        let dac = &mut self.dac;
        let mut reg = self.cpu.i[dac.ireg] as i32;
        let incs = dac.incs as i32;
        let count = dac.size as i32 / (2 * if incs != 0 { incs } else { 1 });
        for _ in 0..count {
            let s = self.board.data_read(reg as u32 & 0x3fff) as i16;
            dac.samples.push(s);
            reg += incs;
        }
        dac.ireg_base = self.cpu.base[dac.ireg] as u16;
        if reg >= dac.ireg_base as i32 + dac.size as i32 {
            reg = dac.ireg_base as i32;
            self.cpu.set_input(IRQ1, true);
            let end = (self.cpu.cycles as Time + 1) * AS_PER_CYCLE;
            self.board.timers.set(end, Tm::Irq1End);
        }
        self.cpu.set_i(dac.ireg, reg as u32);
    }
}

/// A time as MAME's Lua shows one: seconds.milli,micro,nano.
fn mame_time(t: Time) -> String {
    let ns = t / 1_000_000_000;
    format!("{:04}.{:03},{:03},{:03}", ns / 1_000_000_000, ns / 1_000_000 % 1000, ns / 1000 % 1000, ns % 1000)
}

/// MAME sound_tx_callback: a write to TX1 starts autobuffered output.
fn sound_tx(cpu: &mut Adsp, board: &mut Board, dac: &mut Dac, port: u8) {
    if port != 1 {
        return;
    }
    let c = board.control;
    if c[SYSCONTROL] & 0x0800 != 0 && c[S1_AUTOBUF] & 0x0002 != 0 {
        dac.ireg = (c[S1_AUTOBUF] as usize >> 9) & 7;
        let mreg = ((c[S1_AUTOBUF] as usize >> 7) & 3) | (dac.ireg & 4);
        let source = cpu.i[dac.ireg] as u16 & !0xf;
        dac.incs = cpu.m[mreg] as u16;
        dac.size = cpu.l[dac.ireg] as u16;
        cpu.set_i(dac.ireg, source as u32);
        dac.ireg_base = source;
        recompute_sample_rate(board, dac);
    } else {
        board.timers.cancel(Tm::Reg);
    }
}

/// MAME recompute_sample_rate: the half-buffer timer, from now.
fn recompute_sample_rate(board: &mut Board, dac: &mut Dac) {
    let c = board.control;
    let sample_period: Time = if c[S1_CONTROL] & 0x4000 != 0 {
        // internal clock: 16 bits per sample (one channel)
        AS_PER_CYCLE * 2 * (c[S1_SCLKDIV] as Time + 1) * 16
    } else {
        // external 31.25 kHz clock
        1_000_000_000_000_000_000 / 31250
    };
    dac.sample_rate = 1e18 / sample_period as f64;
    if dac.incs != 0 {
        dac.period = sample_period * dac.size as Time / (2 * dac.incs as Time);
        dac.started.get_or_insert(board.time());
        let t = board.time() + dac.period;
        board.timers.set(t, Tm::Reg);
    }
}
