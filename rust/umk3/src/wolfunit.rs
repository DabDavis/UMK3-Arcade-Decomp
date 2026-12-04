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
//! Timing: the main CPU's cycle count (`now`) is the clock; other devices
//! that run their own programs (the PIC) are brought up to the end of each
//! MAME timeslice (`slice_end`), which the driver finds from `next_timer`.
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
    /// Cycles to charge the current instruction (see `take_stall`).
    stall: u64,
    pub security: Security,
    pub sound: Sound,
    /// End of the last MAME timeslice: the scheduler's base time.
    pub base: Time,
    /// The instruction just executed called MAME's scheduler synchronize()
    /// (a timer set to fire now), which ends the main CPU's slice after it.
    pub sync: bool,
    /// Main CPU cycle at which the current slice ends (cached by the driver)
    /// and whether something may have moved it (a blit started, the sound
    /// board ran).
    pub slice_cycle: u64,
    pub retime: bool,
    /// Charge MAME's DCS empty-read stall. Off in lockstep comparisons,
    /// where MAME's (not our HLE's) latch state decides it.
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
            stall: 0,
            security: Security::Hle(SerialPic::new(528)),
            sound: Sound::Hle(hle::Dcs::new()),
            base: 0,
            sync: false,
            slice_cycle: 0,
            retime: false,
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

    /// The next timer after the base time that ends a MAME timeslice, other
    /// than the main CPU's scanline timer (the driver has that one): the
    /// quantum, screen timers, the sound manager's update, the blitter, the
    /// sound board's timers.
    pub fn next_timer(&self) -> Time {
        let base = self.base;
        let k = base / FRAME;
        let screen = [k * FRAME + 15 * LINE, (k + 1) * FRAME, (k + 1) * FRAME + 15 * LINE, (k + 1) * FRAME + 35 * LINE]
            .into_iter()
            .chain((k >= 1).then_some(k * FRAME + 35 * LINE))
            .filter(|&t| t > base)
            .min()
            .unwrap();
        let sound = (base / SOUND_UPDATE + 1) * SOUND_UPDATE;
        let dma = self.dma_done_at.filter(|&t| t > base).unwrap_or(Time::MAX);
        let dcs = match &self.sound {
            Sound::Dcs(d) => (d.next_timer_ps() as Time * AS_PER_PS).max(base + 1),
            Sound::Hle(_) => Time::MAX,
        };
        (base + QUANTUM).min(screen).min(sound).min(dma).min(dcs)
    }

    /// A MAME timeslice ends at `t`: the devices that run after the main CPU
    /// catch up to it.
    pub fn slice_end(&mut self, t: Time) {
        let ps = (t / AS_PER_PS) as u64;
        if let Sound::Dcs(d) = &mut self.sound {
            d.run_to_ps(ps);
        }
        if let Security::Pic(p) = &mut self.security {
            p.run_to(ps);
        }
        self.base = t;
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
        self.sync = true;
        if d & 0x8000 == 0 {
            return;
        }
        if !self.vram_exact() {
            self.hw(a);
        }
        let pixels = blitter::execute(&self.dma, &self.gfx, &mut self.vram);
        self.blits += 1;
        self.retime = true;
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

    fn read_word(&mut self, a: u32) -> u16 {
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
                self.hw(a);
                self.retime = true;
                let (v, empty) = self.sound.read(self.now);
                if empty && self.dcs_stall {
                    self.stall += EMPTY_READ_STALL;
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
                    self.hw(a);
                    self.retime = true;
                    self.security.status() << 12 | self.sound.control(self.now)
                }
                _ => 0xffff,
            },
            0xff80_0000..=0xffff_ffff => self.rom[idx(a, 0xff80_0000)],
            // Unmapped: MAME's default unmap value is 0 (no mirroring). The
            // attract mode reads 41205270.. through a pointer from FF9A13A0.
            _ => 0,
        }
    }

    fn write_word(&mut self, a: u32, d: u16) {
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
                    self.sound.reset_line(d & 0x10 != 0, self.now);
                    self.retime = true;
                    match &mut self.security {
                        Security::Hle(p) => {
                            if d & 0x20 != 0 {
                                p.reset();
                            }
                        }
                        Security::Pic(p) => p.reset_line(d & 0x20 != 0),
                    }
                    self.sync = true;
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
                self.hw(a);
                self.sound.write(d & 0xff, self.now);
                self.retime = true;
                // MAME's dcs data_w synchronizes
                self.sync = true;
            }
            0xff80_0000..=0xffff_ffff => {}
            _ => self.hw(a),
        }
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

/// The sound board: the real one (ADSP-2105 running the sound ROMs) or, with
/// no sound ROMs loaded, a stand-in that answers the boot handshake.
pub enum Sound {
    Hle(hle::Dcs),
    Dcs(Box<dcs::Dcs>),
}

impl Sound {
    fn control(&mut self, now: u64) -> u16 {
        match self {
            Sound::Hle(d) => d.control(),
            Sound::Dcs(d) => d.control(now),
        }
    }

    fn read(&mut self, now: u64) -> (u16, bool) {
        match self {
            Sound::Hle(d) => d.read(),
            Sound::Dcs(d) => {
                let (v, empty) = d.read(now);
                (v & 0xff, empty)
            }
        }
    }

    fn write(&mut self, data: u16, now: u64) {
        match self {
            Sound::Hle(d) => d.write(data, now),
            Sound::Dcs(d) => d.write(data, now),
        }
    }

    /// I/O word 1 bit 4 (sound CPU reset), on every write of that word.
    fn reset_line(&mut self, held: bool, now: u64) {
        match self {
            Sound::Hle(d) => {
                if held {
                    d.reset();
                }
            }
            Sound::Dcs(d) => d.reset_line(held, now),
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
