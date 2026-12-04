//! Check the core against a MAME trace of a PIC16C57.
//!
//!   replay ROM TRACE PORTS
//!
//! ROM: the program as little-endian 16-bit words. TRACE: MAME debugger
//! `trace FILE,<pic>,noloop` output ("PPP: mnemonic" per instruction).
//! PORTS: one "R <reg> <value> ..." line per port read MAME's PIC made
//! (a Lua read tap on its data space); other lines are ignored. The run
//! follows MAME's PC sequence, feeding the reads back, and resets when MAME's
//! PC goes to the reset vector.
use pic16c5x::{Pic16c57, Ports};
use std::io::{BufRead, BufReader};

struct Replay<I: Iterator<Item = (u8, u8)>> {
    reads: I,
    n: u64,
    bad: Option<String>,
}

impl<I: Iterator<Item = (u8, u8)>> Ports for Replay<I> {
    fn read(&mut self, port: usize) -> u8 {
        self.n += 1;
        match self.reads.next() {
            Some((reg, v)) => {
                if (reg & 0x0f) as usize != port + 5 && self.bad.is_none() {
                    self.bad = Some(format!("read {} reads port {port}, MAME read reg {reg:X}", self.n));
                }
                v
            }
            None => {
                self.bad.get_or_insert_with(|| "port log ran out".into());
                0
            }
        }
    }
    fn write(&mut self, _: usize, _: u8, _: u8) {}
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let rom: Vec<u16> = std::fs::read(&a[1]).unwrap().chunks(2).take(2048).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let trace = BufReader::new(std::fs::File::open(&a[2]).unwrap());
    let ports = BufReader::new(std::fs::File::open(&a[3]).unwrap());
    let reads = ports.lines().map_while(Result::ok).filter_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.first() == Some(&"R")).then(|| (u8::from_str_radix(f[1], 16).unwrap(), u8::from_str_radix(f[2], 16).unwrap()))
    });
    let mut io = Replay { reads, n: 0, bad: None };
    let mut pic = Pic16c57::new(&rom);
    let (mut n, mut resets) = (0u64, 0);
    let mut last: Vec<String> = vec![];
    for l in trace.lines().map_while(Result::ok) {
        let Some(pc) = l.get(..3).and_then(|s| u16::from_str_radix(s, 16).ok()) else { continue };
        if l.as_bytes().get(3) != Some(&b':') {
            continue;
        }
        if pc == 0x7ff && pic.pc != 0x7ff {
            pic.reset();
            resets += 1;
        }
        if pic.pc != pc {
            for x in &last {
                println!("  {x}");
            }
            println!("DIVERGENCE after {n} instructions: MAME at {pc:03X}, ours at {:03X} (W={:02X} ST={:02X} FSR={:02X})", pic.pc, pic.w, pic.status, pic.fsr);
            std::process::exit(1);
        }
        pic.step(&mut io);
        if let Some(b) = io.bad.take() {
            println!("after {n} instructions: {b}");
            std::process::exit(1);
        }
        last.push(l);
        if last.len() > 24 {
            last.remove(0);
        }
        n += 1;
    }
    println!("{n} instructions match ({} port reads, {resets} resets, {} cycles)", io.n, pic.cycles);
}
