//! The security PIC: a PIC16C57 running its own program (U64), wired as in
//! MAME's midway_serial_pic_emu_device.
//!
//! The main CPU writes a 4-bit command and a clock bit (bit 4) to the PIC's
//! latch at 01600000, reads the PIC's port B there, and sees the PIC's
//! status (port C bit 6) in bit 12 of I/O word 4. I/O word 1 bit 5 low
//! holds the PIC in reset (MAME resets it on every such write).
//!
//! Timing follows MAME's scheduler: the PIC runs after the main CPU in each
//! timeslice, up to the slice's end (`run_slice`), so it sees everything the
//! main CPU wrote during the slice, and the main CPU sees what the PIC did
//! only from the next slice on. Its time is kept in picoseconds from power-on.

use crate::wolfunit::{Time, AS_PER_PS};
use pic16c5x::{Pic16c57, Ports};

/// One PIC instruction cycle: 4 MHz clock divided by 4.
const PS_PER_CYCLE: u64 = 1_000_000;
const AS_PER_CYCLE: Time = PS_PER_CYCLE as Time * AS_PER_PS;

/// The pins between the PIC and the board (MAME's m_command, m_data_out,
/// m_clk, m_status).
#[derive(Default)]
struct Pins {
    command: u8,
    data_out: u8,
    clk: u8,
    status: u8,
    /// UMK3_PICLOG=FILE: every port read with the PIC's time, as MAME's
    /// Lua read tap logs them ("R addr value s.ms,us,ns").
    log: Option<std::io::BufWriter<std::fs::File>>,
    cycles: u64,
}

impl Ports for Pins {
    fn read(&mut self, port: usize) -> u8 {
        match port {
            0 => self.command,
            // bit 7: clock from the main CPU (bit 2 would be RTC data)
            2 => self.clk << 7,
            _ => 0,
        }
    }

    fn write(&mut self, port: usize, data: u8, _mask: u8) {
        match port {
            1 => self.data_out = data,
            // bit 6: status to the main CPU (bits 1-2 would be RTC clock/data)
            2 => self.status = data >> 6 & 1,
            _ => {}
        }
    }

    fn clock(&mut self, cycles: u64) {
        self.cycles = cycles;
    }

    fn traced(&self) -> bool {
        self.log.is_some()
    }

    fn read_done(&mut self, addr: u8, value: u8) {
        if let Some(f) = self.log.as_mut() {
            use std::io::Write;
            let us = self.cycles;
            let _ = writeln!(f, "R {:X} {:X} {:04}.{:03},{:03},000", addr, value, us / 1_000_000, us / 1000 % 1000, us % 1000);
        }
    }
}

pub struct Pic {
    pub cpu: Pic16c57,
    pins: Pins,
    /// The PIC's local time (MAME's m_localtime), always whole cycles.
    pub local: u64,
}

impl Pic {
    /// `rom`: the U64 dump, 12-bit program words little-endian (the
    /// configuration words after the program are ignored, as MAME does).
    pub fn new(rom: &[u8]) -> Self {
        let words: Vec<u16> = rom.chunks(2).take(2048).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let mut pins = Pins::default();
        if let Some(path) = std::env::var_os("UMK3_PICLOG") {
            pins.log = Some(std::io::BufWriter::new(std::fs::File::create(path).expect("UMK3_PICLOG")));
        }
        Pic { cpu: Pic16c57::new(&words), pins, local: 0 }
    }

    /// The PIC's part of a MAME timeslice ending at `target` (base time
    /// `base`): whole cycles, possibly one past `target`. Returns the
    /// slice's end, lowered to the PIC's time if it stopped short (MAME's
    /// scheduler does that for every CPU).
    pub fn run_slice(&mut self, target: Time, base: Time) -> Time {
        let local = self.local as Time * AS_PER_PS;
        if target < local + AS_PER_CYCLE {
            return target;
        }
        let n = (target - local) / AS_PER_CYCLE;
        let ran = self.cpu.run(&mut self.pins, n as i64) as u64;
        self.local += ran * PS_PER_CYCLE;
        let local = self.local as Time * AS_PER_PS;
        if local < target {
            local.max(base)
        } else {
            target
        }
    }

    /// Main CPU write to 01600000: command (bits 0-3) and clock (bit 4).
    pub fn write(&mut self, data: u16) {
        self.pins.command = data as u8 & 0x0f;
        self.pins.clk = (data >> 4) as u8 & 1;
    }

    pub fn read(&self) -> u16 {
        self.pins.data_out as u16
    }

    pub fn status(&self) -> u16 {
        self.pins.status as u16
    }

    /// I/O word 1 bit 5 (MAME reset_w): low resets the PIC.
    pub fn reset_line(&mut self, high: bool) {
        if !high {
            self.cpu.reset();
        }
    }
}
