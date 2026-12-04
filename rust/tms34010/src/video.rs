//! Video timing: MAME's scanline_callback and the timing-dependent I/O
//! register reads (VCOUNT, HCOUNT, INTPEND's early DI), in CPU cycles.
//!
//! MAME drives the TMS34010 from a screen with a fixed raw geometry (pixel
//! clock, total width and height, first line of vertical blank). At time 0
//! the screen is at the start of vertical blank. A timer fires at the start
//! of the screen line equal to the next VCOUNT; the callback sets VCOUNT,
//! raises DI on DPYINT, reloads/steps DPYADR, and schedules the next line.
//!
//! Event times are kept in pixel clocks. A CPU at cycle `c` reaches an event
//! at pixel time `p` when `c >= floor(p * cpu_hz / pixel_hz)`: MAME's
//! scheduler only runs the CPU while at least one whole cycle remains before
//! the timer.
//!
//! Not modelled: MAME reconfiguring the screen when HTOTAL/VTOTAL/blanking
//! differ from the raw geometry (the game programs the same values), and
//! interlace.

use crate::{ioreg, Cpu, DI};

#[derive(Clone, Debug)]
pub struct Screen {
    /// Pixel clocks per line.
    pub width: u64,
    /// Lines per frame.
    pub height: u64,
    /// First line of vertical blank (the line at time 0).
    pub vblank_start: u64,
    /// CPU cycles per pixel clock, as a fraction num / den.
    pub num: u64,
    pub den: u64,
}

/// What the display hardware scans out for one line (MAME display_params).
#[derive(Clone, Copy, Debug)]
pub struct DisplayParams {
    /// First and one-past-last displayed pixel of the line.
    pub heblnk: u16,
    pub hsblnk: u16,
    /// VRAM row (512 bytes of pixels a row in MAME's layout) and column.
    pub rowaddr: u16,
    pub coladdr: u16,
}

#[derive(Clone, Debug)]
pub(crate) struct Video {
    pub screen: Screen,
    /// VCOUNT value for the next callback, and its pixel time.
    next_v: u16,
    next_px: u64,
    /// Pixel time of the next callback, converted to the CPU cycle at which
    /// it happens.
    pub(crate) next_cycle: u64,
}

impl Screen {
    fn frame(&self) -> u64 {
        self.width * self.height
    }

    /// Pixel time of the next start of screen line `v` strictly after `now`
    /// (MAME screen_device::time_until_pos with hpos 0).
    fn next_line_start(&self, v: u64, now: u64) -> u64 {
        let line = (v + self.height - self.vblank_start) % self.height;
        let base = now - now % self.frame();
        let cur = now - base;
        let mut target = line * self.width;
        // MAME: targetdelta <= curdelta + pixeltime/2 -> next frame.
        if 2 * target <= 2 * cur + 1 {
            target += self.frame();
        }
        base + target
    }

    fn cycle_of(&self, px: u64) -> u64 {
        px * self.num / self.den
    }

    /// Horizontal position at CPU cycle `c` (MAME screen_device::hpos,
    /// which rounds to the nearest pixel).
    fn hpos(&self, c: u64) -> u64 {
        (2 * c * self.den + self.num) / (2 * self.num) % self.width
    }
}

impl Cpu {
    /// Attach a screen: from now on `video_update` runs MAME's scanline timer
    /// and VCOUNT/HCOUNT reads are exact. Call before the first instruction.
    pub fn set_screen(&mut self, screen: Screen) {
        // MAME: m_scantimer->adjust(attotime::zero), param 0.
        self.video = Some(Video { screen, next_v: 0, next_px: 0, next_cycle: 0 });
    }

    /// The next scanline callback: its VCOUNT and CPU cycle.
    pub fn next_scanline(&self) -> Option<(u16, u64)> {
        self.video.as_ref().map(|v| (v.next_v, v.next_cycle))
    }

    /// Pixel time of the next scanline callback (MAME's scantimer expiry).
    pub fn next_scanline_px(&self) -> Option<u64> {
        self.video.as_ref().map(|v| v.next_px)
    }

    /// Run the scanline callbacks due at the current cycle count. Returns
    /// true if a display interrupt was raised. Call before each instruction.
    /// `line(vcount, params)` is called for each displayed line, when MAME
    /// draws it.
    pub fn video_update(&mut self, mut line: impl FnMut(u16, &DisplayParams)) -> bool {
        let mut di = false;
        while let Some(d) = self.video_update_one(&mut line) {
            di |= d;
        }
        di
    }

    /// Run the next scanline callback if it is due at the current cycle
    /// count: Some(display interrupt raised), or None if none is due.
    pub fn video_update_one(&mut self, line: &mut impl FnMut(u16, &DisplayParams)) -> Option<bool> {
        let v = self.video.as_ref()?;
        if self.cycles < v.next_cycle {
            return None;
        }
        let (vc, now) = (v.next_v, v.next_px);
        let di = self.scanline(vc, line);
        let v = self.video.as_mut().unwrap();
        let vtotal = self.io[ioreg::VTOTAL];
        let next = if vc + 1 > vtotal { 0 } else { vc + 1 };
        v.next_v = next;
        v.next_px = v.screen.next_line_start(next as u64, now);
        v.next_cycle = v.screen.cycle_of(v.next_px);
        Some(di)
    }

    /// MAME get_display_params for a 34010 (none if the display is off).
    pub fn display_params(&self) -> Option<DisplayParams> {
        let io = &self.io;
        if io[ioreg::DPYCTL] & 0x8000 == 0 {
            return None;
        }
        let mut dpyadr = io[ioreg::DPYADR];
        if io[ioreg::DPYCTL] & 0x0400 == 0 {
            dpyadr ^= 0xfffc;
        }
        Some(DisplayParams {
            heblnk: io[ioreg::HEBLNK],
            hsblnk: io[ioreg::HSBLNK],
            rowaddr: dpyadr >> 4,
            coladdr: ((dpyadr & 0x007c) << 4) | (io[ioreg::DPYTAP] & 0x3fff),
        })
    }

    /// MAME tms340x0_device::scanline_callback for a master 34010.
    fn scanline(&mut self, vcount: u16, line: &mut impl FnMut(u16, &DisplayParams)) -> bool {
        // MAME draws the line (screen update_partial) before stepping DPYADR.
        if vcount >= self.io[ioreg::VEBLNK] && vcount < self.io[ioreg::VSBLNK] {
            if let Some(p) = self.display_params() {
                line(vcount, &p);
            }
        }
        let io = &mut self.io;
        io[ioreg::VCOUNT] = vcount;
        let mut di = false;
        if io[ioreg::DPYCTL] & 0x8000 != 0 && vcount == io[ioreg::DPYINT] {
            io[ioreg::INTPEND] |= DI;
            di = true;
        }
        if vcount == io[ioreg::VSBLNK] {
            io[ioreg::DPYADR] = io[ioreg::DPYSTRT];
        }
        if vcount >= io[ioreg::VEBLNK] && vcount < io[ioreg::VSBLNK] {
            let a = io[ioreg::DPYADR];
            io[ioreg::DPYADR] = if a & 3 == 0 {
                ((a & 0xfffc).wrapping_sub(io[ioreg::DPYCTL] & 0x03fc)) | (io[ioreg::DPYSTRT] & 3)
            } else {
                (a & 0xfffc) | (a.wrapping_sub(1) & 3)
            };
        }
        di
    }

    /// HCOUNT as MAME computes it from the screen's horizontal position.
    pub(crate) fn hcount(&self) -> u16 {
        let Some(v) = &self.video else { return 0 };
        let s = &v.screen;
        let hpos = s.hpos(self.cycles);
        let total = self.io[ioreg::HTOTAL] as u64 + 1;
        let mut r = hpos * total / s.width + self.io[ioreg::HEBLNK] as u64;
        if r > total {
            r -= total;
        }
        r as u16
    }

    /// MAME's INTPEND read: DI reads as set when VCOUNT + 1 == DPYINT and
    /// the next scanline is less than 600 ns (3.75 cycles) away.
    pub(crate) fn intpend_read(&self) -> u16 {
        let mut r = self.io[ioreg::INTPEND];
        if let Some(v) = &self.video {
            let s = &v.screen;
            let left_x4 = (v.next_px * s.num * 4 / s.den).saturating_sub(self.cycles * 4);
            if self.io[ioreg::VCOUNT].wrapping_add(1) == self.io[ioreg::DPYINT] && left_x4 < 15 {
                r |= DI;
            }
        }
        r
    }
}
