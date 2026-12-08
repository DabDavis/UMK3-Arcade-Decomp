//! The Midway Wolf-unit board, as far as the CPU sees it.
//!
//! Memory map from MAME's midwunit.cpp (bit addresses):
//!   00000000-003FFFFF  VRAM (MAME's two-entries-per-word layout; reads are
//!                      hardware unless the graphics ROM is loaded, since
//!                      the blitter needs it to draw)
//!   01000000-013FFFFF  main RAM (writes to 0106A060-0106A09F cost 100
//!                      cycles, as in MAME's init_umk3)
//!   01400000-0145FFFF  CMOS (write-enabled one write at a time)
//!   01480000-014FFFFF  CMOS write enable
//!   01600000-0160001F  security PIC        (security.rs with the PIC ROM,
//!                      else hle.rs and marked hardware)
//!   01680000-0168001F  sound board (DCS)   (dcs.rs with the sound ROMs, else
//!                      hle.rs; marked hardware either way: MAME's timing
//!                      of the two CPUs differs from ours)
//!   01800000-0187FFFF  I/O: inputs/DIPs; word 1 resets the DCS (bit 4) and
//!                      PIC (bit 5); word 4 is PIC/DCS status (marked hardware)
//!   01880000-018FFFFF  palette RAM
//!   01A00000-01A000FF  DMA blitter (+mirror 01A80000), see blitter.rs; busy
//!                      bit and INT1 timed in CPU cycles (`now`)
//!   01B00000-01B0001F  video control register
//!   02000000-06FFFFFF  graphics ROM reads (when an image is loaded)
//!   FF800000-FFFFFFFF  program ROM
//!
//! Timing: MAME's scheduler. The driver runs the main CPU through each
//! timeslice (`next_target`); the sound CPU and the PIC then run theirs and
//! timers fire (`finish_slice`).
//!
//! Regions marked "hardware" are not emulated exactly: reads return FFFFh
//! (or the HLE's answer) and writes are dropped. Every access to them sets
//! `touched_hw`, so a lockstep comparison can take the result from MAME.

use crate::blitter;
use crate::dcs::{self, EMPTY_READ_STALL};
use crate::hle::{self as hle, SerialPic};
use crate::security::Pic;
use tms34010::Bus;

pub struct Wolf {
    /// When set, every RAM write as (address, old word, wtag) (umk3 natcheck).
    pub wlog: Option<Vec<(u32, u16, u8)>>,
    pub wtag: u8,
    /// When set, every access outside RAM and program ROM as (write?,
    /// address, value, wtag) (umk3 natcheck).
    pub hwlog: Option<Vec<(bool, u32, u16, u8)>>,
    pub rom: Vec<u16>,
    pub ram: Vec<u16>,
    /// Video RAM as MAME's midtunit_video keeps it: each CPU word is two
    /// entries, one per pixel, low byte = colour index, high byte = palette.
    pub vram: Vec<u16>,
    /// Video control register (01B00000); bit 11 selects the VRAM plane the
    /// CPU sees (1: pixel data, 0: palette bytes), bits 8-9 the gfx ROM bank.
    pub control: u16,
    /// Blitter registers (DMA_LRSKIP .. DMA_CONFIG, then LEFT/RIGHTCLIP).
    pub dma: [u16; 18],
    pub cmos: Vec<u16>,
    pub palette: Vec<u16>,
    /// Graphics ROM image (tools/prep_gfx.py); empty if not loaded, and then
    /// reads of it are hardware.
    pub gfx: Vec<u8>,
    cmos_write_enable: bool,
    /// Input ports IN0, IN1, DSW, IN2 (active low; MAME defaults).
    pub ports: [u16; 4],
    /// Last values written to the eight I/O words.
    pub iodata: [u16; 8],
    /// Set by any access to a region that is not emulated yet.
    pub touched_hw: bool,
    /// Address of the last such access.
    pub last_hw: u32,
    /// CPU cycle count at the start of the current instruction (set by the
    /// driver before each step).
    pub now: u64,
    /// Time at which the running blit finishes.
    dma_done_at: Option<Time>,
    /// DMA interrupt line (CPU INT1).
    pub irq: bool,
    /// Blits started (statistics).
    pub blits: u64,
    /// Every blit started (the 18 registers), when set (UMK3_RENDERCHECK).
    pub blit_log: Option<Vec<[u16; 18]>>,
    /// Cycles to charge the current instruction (see `take_stall`).
    stall: u64,
    pub security: Security,
    pub sound: Sound,
    /// End of the last MAME timeslice: the scheduler's base time.
    pub base: Time,
    /// The current timeslice's target, and the main CPU cycle at which it
    /// has run its part (MAME: the cycles it was given are spent).
    pub slice_target: Time,
    pub slice_cycle: u64,
    /// The instruction just executed called MAME's synchronize() (a timer
    /// set to fire at the instruction's start, given here), which ends the
    /// main CPU's slice after it.
    pub sync_at: Option<Time>,
    /// That timer, until it fires.
    main_sync: Option<Time>,
    /// MAME's quantum list: (requested quantum, expiry), shortest first;
    /// the last is the default 1/60 s, never expiring.
    quanta: Vec<(Time, Time)>,
    /// Charge MAME's DCS empty-read stall. Off in lockstep comparisons
    /// with the stand-in board, whose latch is not MAME's.
    pub dcs_stall: bool,
}

/// MAME midwunit: 8 MHz pixel clock, 506 x 289 total, vertical blank from
/// line 274. The CPU runs at 50 MHz / 8 = 6.25 MHz: 25/32 cycle a pixel.
pub fn screen() -> tms34010::Screen {
    tms34010::Screen { width: 506, height: 289, vblank_start: 274, num: 25, den: 32 }
}

/// Time in attoseconds since power-on: MAME's attotime as one number.
/// (Everything but MAME's 1/60 s scheduling quantum is whole picoseconds.)
pub type Time = u128;
pub const AS_PER_PS: Time = 1_000_000;
/// MAME's TMS34010 runs at 50 MHz / 8: 160 ns a cycle.
pub const AS_PER_CYCLE: Time = 160_000 * AS_PER_PS;
/// 8 MHz pixel clock.
pub const AS_PER_PIXEL: Time = 125_000 * AS_PER_PS;
/// A blit takes 41 ns a pixel.
const AS_PER_BLIT_PIXEL: Time = 41_000 * AS_PER_PS;
/// MAME's sound manager updates its streams 50 times a second (a timer).
const SOUND_UPDATE: Time = 20_000_000_000 * AS_PER_PS;
/// MAME's default scheduling quantum (no driver sets one): 1/60 s.
const QUANTUM: Time = 1_000_000_000_000_000_000 / 60;
/// The screen (506 x 289 pixel clocks) starts at the top of vertical
/// blank, line 274. Its timers: vertical blank start (from the end of the
/// first frame on), vertical blank end 35 lines later (likewise), and line 0,
/// 15 lines into every frame.
const LINE: Time = 506 * AS_PER_PIXEL;
const FRAME: Time = 289 * LINE;

/// The main CPU cycle in which time `t` falls: MAME runs the CPU through a
/// slice ending at `t` while instructions start before this.
pub fn cycle_of(t: Time) -> u64 {
    (t / AS_PER_CYCLE) as u64
}

/// DIP switches as MAME's mk3 input defaults set them: test switch off,
/// two counters, USA-1 coinage from CMOS, bill validator off, attract
/// sound, blood and violence on; unused active-low bits high.
pub const DSW_DEFAULT: u16 = 0xfd7d;

fn idx(addr: u32, base: u32) -> usize {
    ((addr - base) >> 4) as usize
}

impl Wolf {
    /// `prog` is the 1 MiB interleaved program image (tools/prep_rom.py).
    pub fn new(prog: &[u8]) -> Self {
        assert_eq!(prog.len(), 0x10_0000, "program image must be 1 MiB");
        let rom = prog.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        Wolf {
            rom,
            ram: vec![0; 0x40_0000 / 16],
            vram: vec![0; 0x40_0000 / 16 * 2],
            control: 0,
            dma: [0; 18],
            cmos: vec![0; 0x6_0000 / 16],
            palette: vec![0; 0x8_0000 / 16],
            gfx: vec![],
            cmos_write_enable: false,
            ports: [0xffff, 0xffff, DSW_DEFAULT, 0xffff],
            iodata: [0; 8],
            touched_hw: false,
            last_hw: 0,
            now: 0,
            dma_done_at: None,
            irq: false,
            blits: 0,
            blit_log: None,
            stall: 0,
            wlog: None,
            wtag: 0,
            hwlog: None,
            security: Security::Hle(SerialPic::new(528)),
            sound: Sound::Hle(hle::Dcs::new()),
            base: 0,
            slice_target: 0,
            slice_cycle: 0,
            sync_at: None,
            main_sync: None,
            quanta: vec![(QUANTUM, Time::MAX)],
            dcs_stall: true,
        }
    }

    const DMA_COMMAND: usize = blitter::COMMAND;
    const DMA_PALETTE: usize = blitter::PALETTE;
    const DMA_CONFIG: usize = blitter::CONFIG;

    /// VRAM contents are only right if the blitter can draw.
    fn vram_exact(&self) -> bool {
        !self.gfx.is_empty()
    }

    /// The first main CPU cycle at which the driver has board work before
    /// an instruction: the end of the CPU's part of the timeslice, a blit
    /// finishing, the stand-in sound board's reply. (Recompiled code runs
    /// up to it without the driver.)
    pub fn horizon(&self) -> u64 {
        let mut h = self.slice_cycle;
        if let Some(t) = self.dma_done_at {
            h = h.min(cycle_of(t));
        }
        if let Sound::Hle(d) = &self.sound {
            h = h.min(d.next_event());
        }
        h
    }

    /// Advance to `self.now`: finish a blit whose time is up (MAME's
    /// dma_done timer: busy bit off, IRQ line on). Call before each step.
    pub fn update(&mut self) {
        if let Sound::Hle(d) = &mut self.sound {
            d.update(self.now);
        }
        if let Some(t) = self.dma_done_at {
            if self.now >= cycle_of(t) {
                self.dma_done_at = None;
                self.dma[Self::DMA_COMMAND] &= !0x8000;
                self.irq = true;
            }
        }
    }

    /// Finish a running blit now (busy bit off, IRQ line on): rewritten
    /// code that waits for the blitter does not spin, so the blit it waits
    /// for is done when it looks.
    pub fn blit_finish(&mut self) {
        if self.dma_done_at.take().is_some() {
            self.dma[Self::DMA_COMMAND] &= !0x8000;
            self.irq = true;
        }
    }

    /// The scheduler's first timer other than the board's: the screen
    /// timers, the sound manager's update, the blitter, the main CPU's
    /// scanline timer (`line`, the driver has that one) and a pending
    /// synchronize() from the main CPU.
    fn ext_head(&self, line: Time) -> Time {
        let base = self.base;
        // The screen's timers: lines 15 and 35 of each frame (35 not in the
        // first) and each frame's start; the first after `base`.
        let k = base / FRAME;
        let start = k * FRAME;
        let screen = if base < start + 15 * LINE {
            start + 15 * LINE
        } else if k >= 1 && base < start + 35 * LINE {
            start + 35 * LINE
        } else {
            start + FRAME
        };
        let sound = (base / SOUND_UPDATE + 1) * SOUND_UPDATE;
        let dma = self.dma_done_at.filter(|&t| t > base).unwrap_or(Time::MAX);
        screen.min(sound).min(dma).min(line).min(self.main_sync.unwrap_or(Time::MAX))
    }

    /// The scheduler's first timer.
    fn head(&self, line: Time) -> Time {
        let dcs = match &self.sound {
            Sound::Dcs(d) => d.head(),
            Sound::Hle(_) => Time::MAX,
        };
        self.ext_head(line).min(dcs)
    }

    /// The next timeslice's target (MAME timeslice): the end of the current
    /// quantum, or the first timer if that comes sooner.
    pub fn next_target(&self, line: Time) -> Time {
        self.head(line).min(self.base + self.quanta[0].0)
    }

    /// MAME add_quantum at time `now`.
    fn add_quantum(&mut self, quantum: Time, now: Time, duration: Time) {
        let expire = now + duration;
        self.quanta.retain(|q| now < q.1);
        match self.quanta.iter().position(|q| q.0 >= quantum) {
            Some(i) if self.quanta[i].0 == quantum => self.quanta[i].1 = self.quanta[i].1.max(expire),
            Some(i) => self.quanta.insert(i, (quantum, expire)),
            None => self.quanta.push((quantum, expire)),
        }
    }

    /// The main CPU has run its part of the timeslice ending at `t` (or
    /// ended it early, at `t`): the devices after it run theirs (they may
    /// end it earlier still), and if that reaches the first timer, timers
    /// fire. Returns whether the scanline timer (`line`) fired.
    pub fn finish_slice(&mut self, t: Time, line: Time) -> bool {
        let base = self.base;
        let ext = self.ext_head(line);
        let mut target = t;
        // MAME's execute list: active devices in order (main CPU, sound
        // CPU, PIC), then suspended ones.
        if let Sound::Dcs(d) = &mut self.sound {
            if !d.suspended() {
                target = d.run_slice(target, base, ext);
            }
        }
        if let Security::Pic(p) = &mut self.security {
            target = p.run_slice(target, base);
        }
        if let Sound::Dcs(d) = &mut self.sound {
            if d.suspended() {
                target = d.run_slice(target, base, ext);
            }
        }

        self.base = target;
        if target < self.head(line) {
            return false;
        }
        // execute_timers
        if self.main_sync.is_some_and(|m| m <= target) {
            self.main_sync = None;
        }
        if let Sound::Dcs(d) = &mut self.sound {
            d.fire(target);
            for now in std::mem::take(&mut d.boosts) {
                self.add_quantum(dcs::BOOST_QUANTUM, now, dcs::BOOST_TIME);
            }
        }
        // the next timeslice() call drops expired quanta
        while target >= self.quanta[0].1 {
            self.quanta.remove(0);
        }
        target >= line
    }

    /// Cycles MAME's eat_cycles(n) takes from the main CPU now: no more
    /// than are left in its slice.
    fn eat_cycles(&mut self, n: u64) {
        let left = self.slice_cycle.saturating_sub(self.now + self.stall);
        self.stall += n.min(left);
    }

    /// The driver ended the main CPU's slice for a synchronize() timer at
    /// `at`: it is pending until it fires.
    pub fn note_sync(&mut self, at: Time) {
        self.main_sync = Some(self.main_sync.map_or(at, |m| m.min(at)));
    }

    /// MAME's time for the running main CPU: its cycles so far, including
    /// any eaten during the current instruction.
    fn time(&self) -> Time {
        (self.now + self.stall) as Time * AS_PER_CYCLE
    }

    /// The current instruction calls synchronize().
    fn sync(&mut self) {
        let t = self.time();
        self.sync_at = Some(self.sync_at.map_or(t, |s| s.min(t)));
    }

    /// VRAM word as the CPU would read it now (no side effects).
    pub fn peek_vram(&self, a: u32) -> u16 {
        self.vram_read(a)
    }

    fn vram_read(&self, a: u32) -> u16 {
        let o = idx(a, 0) * 2;
        let (p0, p1) = (self.vram[o], self.vram[o + 1]);
        if self.control & 0x0800 != 0 {
            (p0 & 0x00ff) | (p1 << 8)
        } else {
            (p0 >> 8) | (p1 & 0xff00)
        }
    }

    fn vram_write(&mut self, a: u32, d: u16) {
        let o = idx(a, 0) * 2;
        if self.control & 0x0800 != 0 {
            let pal = self.dma[Self::DMA_PALETTE];
            self.vram[o] = (d & 0xff) | (pal & 0xff) << 8;
            self.vram[o + 1] = (d >> 8) | (pal & 0xff00);
        } else {
            self.vram[o] = (self.vram[o] & 0xff) | (d & 0xff) << 8;
            self.vram[o + 1] = (self.vram[o + 1] & 0xff) | (d & 0xff00);
        }
    }

    fn dma_write(&mut self, a: u32, d: u16) {
        const MAP: [[usize; 16]; 2] = [
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 16, 17, 14, 15],
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
        ];
        let bank = (self.dma[Self::DMA_CONFIG] >> 5) as usize & 1;
        let reg = MAP[bank][idx(a, 0x01a0_0000) & 15];
        self.dma[reg] = d;
        if reg != Self::DMA_COMMAND {
            return;
        }
        self.irq = false;
        self.sync();
        if d & 0x8000 == 0 {
            return;
        }
        if !self.vram_exact() {
            self.hw(a);
        }
        let pixels = blitter::execute(&self.dma, &self.gfx, &mut self.vram);
        self.blits += 1;
        if let Some(l) = self.blit_log.as_mut() {
            l.push(self.dma);
        }
        self.dma_done_at = Some(self.now as Time * AS_PER_CYCLE + pixels as Time * AS_PER_BLIT_PIXEL);
    }

    fn hw(&mut self, addr: u32) {
        self.touched_hw = true;
        self.last_hw = addr;
    }
}

impl Bus for Wolf {
    fn take_stall(&mut self) -> u64 {
        std::mem::take(&mut self.stall)
    }

    /// RAM and ROM inline (a fetch at a constant address folds to one
    /// load); everything else in `read_slow`.
    #[inline(always)]
    fn read_word(&mut self, a: u32) -> u16 {
        if a >= 0xff80_0000 {
            if let Some(&v) = self.rom.get(idx(a, 0xff80_0000)) {
                return v;
            }
        } else if a.wrapping_sub(0x0100_0000) < 0x40_0000 {
            return self.ram[idx(a, 0x0100_0000)];
        }
        self.read_slow(a)
    }

    #[inline(always)]
    fn write_word(&mut self, a: u32, d: u16) {
        // RAM outside the palette queue pointers (see write_slow).
        if a.wrapping_sub(0x0100_0000) < 0x40_0000 && a.wrapping_sub(0x0106_a060) >= 0x40 {
            if let Some(l) = self.wlog.as_mut() {
                l.push((a, self.ram[idx(a, 0x0100_0000)], self.wtag));
            }
            self.ram[idx(a, 0x0100_0000)] = d;
            return;
        }
        self.write_slow(a, d)
    }

    // MAME midtunit_video: a transfer moves one 512-word row (1024 entries).
    fn to_shiftreg(&mut self, addr: u32, sr: &mut [u16]) -> bool {
        let o = (addr >> 3) as usize;
        let n = 1024.min(self.vram.len() - o);
        sr[..n].copy_from_slice(&self.vram[o..o + n]);
        if !self.vram_exact() {
            self.hw(addr);
        }
        true
    }

    fn from_shiftreg(&mut self, addr: u32, sr: &[u16]) -> bool {
        let o = (addr >> 3) as usize;
        let n = 1024.min(self.vram.len() - o);
        self.vram[o..o + n].copy_from_slice(&sr[..n]);
        true
    }
}

impl Wolf {
    #[inline(never)]
    fn read_slow(&mut self, a: u32) -> u16 {
        let v = self.read_slow_inner(a);
        if let Some(l) = self.hwlog.as_mut() {
            if a.wrapping_sub(0x0100_0000) >= 0x40_0000 {
                l.push((false, a, v, self.wtag));
            }
        }
        v
    }

    fn read_slow_inner(&mut self, a: u32) -> u16 {
        match a {
            0x0000_0000..=0x003f_ffff => {
                if !self.vram_exact() {
                    self.hw(a);
                }
                self.vram_read(a)
            }
            0x0100_0000..=0x013f_ffff => self.ram[idx(a, 0x0100_0000)],
            0x0140_0000..=0x0145_ffff => self.cmos[idx(a, 0x0140_0000)],
            0x0188_0000..=0x018f_ffff => self.palette[idx(a, 0x0188_0000)],
            0x01a0_0000..=0x01a0_00ff | 0x01a8_0000..=0x01a8_00ff => {
                // Register 0 reads as 1 (MAME: "rmpgwt reads 0 expecting status").
                let reg = (idx(a & !0x0008_0000, 0x01a0_0000) & 15).max(1);
                self.dma[reg]
            }
            0x01b0_0000..=0x01b0_001f => self.control,
            0x0160_0000..=0x0160_001f => match &mut self.security {
                Security::Hle(p) => {
                    let v = p.read();
                    self.hw(a);
                    v
                }
                Security::Pic(p) => p.read(),
            },
            0x0168_0000..=0x0168_001f => {
                if let Sound::Hle(_) = self.sound {
                    self.hw(a);
                }
                let at = self.time();
                let (v, empty) = self.sound.read(at);
                if empty && self.dcs_stall {
                    self.eat_cycles(EMPTY_READ_STALL);
                }
                v
            }
            0x0200_0000..=0x06ff_ffff => {
                // MAME midwunit_gfxrom_r: bank = 0x800000 bytes * control bits 8-9.
                let o = 0x80_0000 * ((self.control as usize >> 8) & 3) + idx(a, 0x0200_0000) * 2;
                match self.gfx.get(o..o + 2) {
                    Some(b) => u16::from_le_bytes([b[0], b[1]]),
                    None => {
                        self.hw(a);
                        0xffff
                    }
                }
            }
            // I/O: eight words mirrored through the region (UMK3 does not shuffle).
            0x0180_0000..=0x0187_ffff => match idx(a, 0x0180_0000) % 8 {
                n @ 0..=3 => self.ports[n],
                4 => {
                    // security PIC status << 12 | DCS latch control
                    if let Sound::Hle(_) = self.sound {
                        self.hw(a);
                    }
                    self.security.status() << 12 | self.sound.control()
                }
                _ => 0xffff,
            },
            0xff80_0000..=0xffff_ffff => self.rom[idx(a, 0xff80_0000)],
            // Unmapped: MAME's default unmap value is 0 (no mirroring). The
            // attract mode reads 41205270.. through a pointer from FF9A13A0.
            _ => 0,
        }
    }

    #[inline(never)]
    fn write_slow(&mut self, a: u32, d: u16) {
        if let Some(l) = self.hwlog.as_mut() {
            if a.wrapping_sub(0x0100_0000) >= 0x40_0000 {
                l.push((true, a, d, self.wtag));
            }
        }
        match a {
            0x0000_0000..=0x003f_ffff => self.vram_write(a, d),
            0x01a0_0000..=0x01a0_00ff | 0x01a8_0000..=0x01a8_00ff => self.dma_write(a & !0x0008_0000, d),
            0x01b0_0000..=0x01b0_001f => self.control = d,
            0x0100_0000..=0x013f_ffff => {
                if (0x0106_a060..=0x0106_a09f).contains(&a) {
                    // MAME's umk3_palette_hack_w: the palette queue pointers.
                    // MAME's TMS34010 timing ignores the instruction cache, so
                    // the CPU runs fast and the 17-entry queue can wrap (wrong
                    // colours). MAME charges 100 cycles per write; so do we.
                    self.stall += 100;
                }
                if let Some(l) = self.wlog.as_mut() {
                    l.push((a, self.ram[idx(a, 0x0100_0000)], self.wtag));
                }
                self.ram[idx(a, 0x0100_0000)] = d
            }
            0x0140_0000..=0x0145_ffff => {
                if self.cmos_write_enable {
                    self.cmos[idx(a, 0x0140_0000)] = d;
                    self.cmos_write_enable = false;
                }
            }
            0x0148_0000..=0x014f_ffff => self.cmos_write_enable = true,
            0x0188_0000..=0x018f_ffff => self.palette[idx(a, 0x0188_0000)] = d,
            0x0180_0000..=0x0187_ffff => {
                let n = idx(a, 0x0180_0000) % 8;
                self.iodata[n] = d;
                if n == 1 {
                    // bit 4: sound CPU held in reset, bit 5: security PIC
                    // reset. MAME sets the sound CPU's reset line, which
                    // synchronizes.
                    let at = self.time();
                    self.sound.reset_line(d & 0x10 != 0, at);
                    match &mut self.security {
                        Security::Hle(p) => {
                            if d & 0x20 != 0 {
                                p.reset();
                            }
                        }
                        Security::Pic(p) => p.reset_line(d & 0x20 != 0),
                    }
                    self.sync();
                }
            }
            0x0160_0000..=0x0160_001f => match &mut self.security {
                Security::Hle(p) => {
                    p.write(d & 0xff);
                    self.hw(a);
                }
                Security::Pic(p) => {
                    // MAME security_w: offset 0 only
                    if a == 0x0160_0000 {
                        p.write(d & 0xff);
                    }
                }
            },
            0x0168_0000..=0x0168_001f => {
                if let Sound::Hle(_) = self.sound {
                    self.hw(a);
                }
                let at = self.time();
                self.sound.write(d & 0xff, self.now, at);
                // MAME's dcs data_w synchronizes
                self.sync();
            }
            0xff80_0000..=0xffff_ffff => {}
            _ => self.hw(a),
        }
    }
}

/// The sound board: the real one (ADSP-2105 running the sound ROMs) or, with
/// no sound ROMs loaded, a stand-in that answers the boot handshake.
pub enum Sound {
    Hle(hle::Dcs),
    Dcs(Box<dcs::Dcs>),
}

impl Sound {
    fn control(&mut self) -> u16 {
        match self {
            Sound::Hle(d) => d.control(),
            Sound::Dcs(d) => d.control_r(),
        }
    }

    fn read(&mut self, at: Time) -> (u16, bool) {
        match self {
            Sound::Hle(d) => d.read(),
            Sound::Dcs(d) => {
                let (v, empty) = d.data_r(at);
                (v & 0xff, empty)
            }
        }
    }

    /// A command at main CPU cycle `now`, time `at`.
    fn write(&mut self, data: u16, now: u64, at: Time) {
        match self {
            Sound::Hle(d) => d.write(data, now),
            Sound::Dcs(d) => d.data_w(data, at),
        }
    }

    /// I/O word 1 bit 4 (sound CPU reset), on every write of that word at
    /// time `at`.
    fn reset_line(&mut self, held: bool, at: Time) {
        match self {
            Sound::Hle(d) => {
                if held {
                    d.reset();
                }
            }
            Sound::Dcs(d) => d.reset_w(!held, at),
        }
    }

    /// Sound commands received so far.
    pub fn commands(&self) -> &[u16] {
        match self {
            Sound::Hle(d) => &d.commands,
            Sound::Dcs(d) => &d.commands,
        }
    }
}

/// The security chip: MAME's simulation of its replies (no ROM), or the PIC
/// running its program.
pub enum Security {
    Hle(SerialPic),
    Pic(Box<Pic>),
}

impl Security {
    fn status(&self) -> u16 {
        match self {
            Security::Hle(p) => p.status(),
            Security::Pic(p) => p.status(),
        }
    }
}
