//! Player inputs: the cabinet controls as bits of the Wolf-unit input
//! ports (MAME's mk3 layout), and input scripts.
//!
//! Ports are active low. IN0: P1 stick + HP/BL/HK (bits 0-6), P2 the same in
//! bits 8-14. IN1: P1 LP/LK/RN (bits 0-2), P2 (bits 4-6). IN2: coins, starts,
//! service, slam.
//!
//! An input script is text, one line per change:
//!     FRAME IN0 IN1 IN2        (hex words, as the ports read)
//! The values take effect once frame FRAME has been scanned out (our frame
//! numbering, MAME's frame number for snapshots), and hold until the next
//! line. `#` starts a comment. Frames must not decrease.

/// One player's controls. Bit order is ours; `ports` places them.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Pad(pub u16);

impl Pad {
    pub const UP: u16 = 1 << 0;
    pub const DOWN: u16 = 1 << 1;
    pub const LEFT: u16 = 1 << 2;
    pub const RIGHT: u16 = 1 << 3;
    pub const HP: u16 = 1 << 4;
    pub const BLOCK: u16 = 1 << 5;
    pub const HK: u16 = 1 << 6;
    pub const LP: u16 = 1 << 7;
    pub const LK: u16 = 1 << 8;
    pub const RUN: u16 = 1 << 9;
    pub const COIN: u16 = 1 << 10;
    pub const START: u16 = 1 << 11;
}

/// Cabinet-wide switches (IN2 bits other than coins and starts).
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Cabinet {
    /// Service coin (IN2 bit 6).
    pub service: bool,
    /// Test button (IN2 bit 4, MAME's PORT_SERVICE_NO_TOGGLE).
    pub test: bool,
}

/// IN0, IN1, IN2 for these controls.
pub fn ports(p1: Pad, p2: Pad, cab: Cabinet) -> [u16; 3] {
    let low = |p: Pad| (p.0 & 0x7f) as u32; // stick, HP, BL, HK
    let high = |p: Pad| ((p.0 >> 7) & 7) as u32; // LP, LK, RN
    let in0 = low(p1) | low(p2) << 8;
    let in1 = high(p1) | high(p2) << 4;
    let bit = |b: bool, n: u32| (b as u32) << n;
    let in2 = bit(p1.0 & Pad::COIN != 0, 0)
        | bit(p2.0 & Pad::COIN != 0, 1)
        | bit(p1.0 & Pad::START != 0, 2)
        | bit(cab.test, 4)
        | bit(p2.0 & Pad::START != 0, 5)
        | bit(cab.service, 6);
    [!in0 as u16, !in1 as u16, !in2 as u16]
}

/// Port values (IN0, IN1, IN2) by frame.
pub struct Script {
    lines: Vec<(u64, [u16; 3])>,
    next: usize,
}

impl Script {
    pub fn load(path: &str) -> Self {
        let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut lines = vec![];
        for (i, l) in text.lines().enumerate() {
            let l = l.split('#').next().unwrap().trim();
            if l.is_empty() {
                continue;
            }
            let f: Vec<&str> = l.split_whitespace().collect();
            let bad = || -> ! { panic!("{path}:{}: want FRAME IN0 IN1 IN2", i + 1) };
            if f.len() != 4 {
                bad();
            }
            let frame: u64 = f[0].parse().unwrap_or_else(|_| bad());
            let w = |s: &str| u16::from_str_radix(s, 16).unwrap_or_else(|_| bad());
            if lines.last().is_some_and(|&(p, _)| p > frame) {
                panic!("{path}:{}: frames go backwards", i + 1);
            }
            lines.push((frame, [w(f[1]), w(f[2]), w(f[3])]));
        }
        Script { lines, next: 0 }
    }

    /// The port values that change once frame `frame` is complete.
    pub fn at(&mut self, frame: u64) -> Option<[u16; 3]> {
        let mut out = None;
        while let Some(&(f, v)) = self.lines.get(self.next) {
            if f > frame {
                break;
            }
            out = Some(v);
            self.next += 1;
        }
        out
    }
}

/// Writes a script: a line whenever the ports change.
pub struct Recorder {
    out: std::io::BufWriter<std::fs::File>,
    last: [u16; 3],
}

impl Recorder {
    pub fn create(path: &str) -> Self {
        use std::io::Write;
        let f = std::fs::File::create(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut out = std::io::BufWriter::new(f);
        writeln!(out, "# umk3 input script: FRAME IN0 IN1 IN2 (see rust/umk3/src/input.rs)").unwrap();
        Recorder { out, last: [0xffff; 3] }
    }

    pub fn frame(&mut self, frame: u64, p: [u16; 3]) {
        use std::io::Write;
        if p != self.last {
            writeln!(self.out, "{frame} {:04X} {:04X} {:04X}", p[0], p[1], p[2]).unwrap();
            self.out.flush().unwrap(); // keep it if the process is killed
            self.last = p;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_is_all_high() {
        assert_eq!(ports(Pad(0), Pad(0), Cabinet::default()), [0xffff; 3]);
    }

    #[test]
    fn bits_match_mame_mk3() {
        let p = |b| ports(Pad(b), Pad(0), Cabinet::default());
        assert_eq!(p(Pad::RIGHT), [!0x0008, 0xffff, 0xffff]);
        assert_eq!(p(Pad::BLOCK), [!0x0020, 0xffff, 0xffff]);
        assert_eq!(p(Pad::RUN), [0xffff, !0x0004, 0xffff]);
        assert_eq!(p(Pad::COIN | Pad::START), [0xffff, 0xffff, !0x0005]);
        let q = |b| ports(Pad(0), Pad(b), Cabinet::default());
        assert_eq!(q(Pad::HK), [!0x4000, 0xffff, 0xffff]);
        assert_eq!(q(Pad::LP), [0xffff, !0x0010, 0xffff]);
        assert_eq!(q(Pad::COIN | Pad::START), [0xffff, 0xffff, !0x0022]);
    }
}
