//! The Midway Wolf-unit board, as far as the CPU sees it.
//!
//! Memory map from MAME's midwunit.cpp (bit addresses):
//!   00000000-003FFFFF  VRAM (MAME's two-entries-per-word layout; reads are
//!                      hardware until the blitter is emulated)
//!   01000000-013FFFFF  main RAM
//!   01400000-0145FFFF  CMOS (write-enabled one write at a time)
//!   01480000-014FFFFF  CMOS write enable
//!   01600000-0160001F  security PIC        (hardware)
//!   01680000-0168001F  sound board (DCS)   (hardware)
//!   01800000-0187FFFF  I/O: inputs/DIPs emulated; word 4 (PIC/DCS status) is hardware
//!   01880000-018FFFFF  palette RAM
//!   01A00000-01A000FF  DMA blitter (+mirror 01A80000): registers kept; status
//!                      reads and blits are hardware
//!   01B00000-01B0001F  video control register
//!   02000000-06FFFFFF  graphics ROM reads (when an image is loaded)
//!   FF800000-FFFFFFFF  program ROM
//!
//! Regions marked "hardware" are not emulated yet: reads return FFFFh and
//! writes are dropped. Every access to them sets `touched_hw`, so a lockstep
//! comparison can take the result from MAME instead.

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
        }
    }

    const DMA_COMMAND: usize = 1;
    const DMA_PALETTE: usize = 8;
    const DMA_CONFIG: usize = 15;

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
        if reg == Self::DMA_COMMAND && d & 0x8000 != 0 {
            // A blit: drawing and its completion IRQ are not emulated yet.
            self.hw(a);
        }
    }

    fn hw(&mut self, addr: u32) {
        self.touched_hw = true;
        self.last_hw = addr;
    }
}

impl Bus for Wolf {
    fn read_word(&mut self, a: u32) -> u16 {
        match a {
            0x0000_0000..=0x003f_ffff => {
                // The blitter draws here and is not emulated yet.
                self.hw(a);
                self.vram_read(a)
            }
            0x0100_0000..=0x013f_ffff => self.ram[idx(a, 0x0100_0000)],
            0x0140_0000..=0x0145_ffff => self.cmos[idx(a, 0x0140_0000)],
            0x0188_0000..=0x018f_ffff => self.palette[idx(a, 0x0188_0000)],
            0x01a0_0000..=0x01a0_00ff | 0x01a8_0000..=0x01a8_00ff => {
                // Register 0 reads as 1 (MAME: "rmpgwt reads 0 expecting status").
                let reg = (idx(a & !0x0008_0000, 0x01a0_0000) & 15).max(1);
                if reg == Self::DMA_COMMAND {
                    // Busy bit clears when the blit finishes: timing not emulated.
                    self.hw(a);
                }
                self.dma[reg]
            }
            0x01b0_0000..=0x01b0_001f => self.control,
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
                    // security PIC status << 12 | DCS control: not emulated.
                    self.hw(a);
                    0xffff
                }
                _ => 0xffff,
            },
            0xff80_0000..=0xffff_ffff => self.rom[idx(a, 0xff80_0000)],
            _ => {
                self.hw(a);
                0xffff
            }
        }
    }

    fn write_word(&mut self, a: u32, d: u16) {
        match a {
            0x0000_0000..=0x003f_ffff => self.vram_write(a, d),
            0x01a0_0000..=0x01a0_00ff | 0x01a8_0000..=0x01a8_00ff => self.dma_write(a & !0x0008_0000, d),
            0x01b0_0000..=0x01b0_001f => self.control = d,
            0x0100_0000..=0x013f_ffff => self.ram[idx(a, 0x0100_0000)] = d,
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
                    // bit 4: sound CPU reset, bit 5: security PIC reset.
                    self.hw(a);
                }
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
        self.hw(addr); // VRAM content depends on the blitter.
        true
    }

    fn from_shiftreg(&mut self, addr: u32, sr: &[u16]) -> bool {
        let o = (addr >> 3) as usize;
        let n = 1024.min(self.vram.len() - o);
        self.vram[o..o + n].copy_from_slice(&sr[..n]);
        true
    }
}
