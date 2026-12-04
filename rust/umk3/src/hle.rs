//! High-level stand-ins for the two boards the main CPU talks to but we do
//! not emulate at the chip level: the security PIC and the DCS sound board.
//!
//! Both are polled with timeout loops, so their exact timing decides how
//! many instructions a poll takes. MAME emulates the real chips (PIC16C57,
//! ADSP-2105); these do not match that timing, so a lockstep comparison
//! still takes the values MAME read (the accesses are marked as hardware).
//! They are for running the game on its own.

/// MAME's midway_serial_pic_device (the simulation, not the PIC program):
/// clocks out 16 bytes encoding a serial number, game number and date.
pub struct SerialPic {
    data: [u8; 16],
    buff: u8,
    idx: usize,
    status: u8,
}

impl SerialPic {
    /// `upper` is the game number. MAME uses 528 for the W-unit games:
    /// "development PIC code, all games check for [it] in addition to their
    /// own". Serial low digit 6 and date 1994-12-11 are MAME's defaults; the
    /// two random bytes are 0 here.
    pub fn new(upper: u32) -> Self {
        let mut pic = SerialPic { data: [0; 16], buff: 0, idx: 0, status: 0 };
        pic.generate(upper, 1994, 12, 11, 6);
        pic
    }

    fn generate(&mut self, upper: u32, year: u32, month: u32, day: u32, low_digit: u32) {
        let serial = 123_450 + upper * 1_000_000 + low_digit;
        let digit = |n: u32| (serial / 10u32.pow(8 - n)) % 10;
        let d = &mut self.data;
        let (r12, r13) = (0u32, 0u32);
        d[12] = r12 as u8;
        d[13] = r13 as u8;
        d[14] = 0;
        d[15] = 0;
        let t = 0x174 * (year - 1980) + 0x1f * (month - 1) + day;
        d[10] = (t >> 8) as u8;
        d[11] = t as u8;
        let t = digit(4) + digit(7) * 10 + digit(1) * 100;
        let t = (t + 5 * r13) * 0x1bcd + 0x1f3f0;
        d[7..10].copy_from_slice(&t.to_le_bytes()[..3]);
        let t = digit(6) + digit(8) * 10 + digit(0) * 100 + digit(2) * 10000;
        let t = (t + 2 * r13 + r12) * 0x107f + 0x71e259;
        d[3..7].copy_from_slice(&t.to_le_bytes());
        let t = digit(5) * 10 + digit(3) * 100;
        let t = (t + r12) * 0x245 + 0x3d74;
        d[0..3].copy_from_slice(&t.to_le_bytes()[..3]);
    }

    /// Reset line (I/O word 1 bit 5; MAME resets while it is high).
    pub fn reset(&mut self) {
        self.idx = 0;
        self.status = 0;
        self.buff = 0;
    }

    pub fn status(&self) -> u16 {
        self.status as u16
    }

    pub fn read(&mut self) -> u16 {
        self.status = 1;
        self.buff as u16
    }

    pub fn write(&mut self, data: u16) {
        // status reflects the clock bit; a falling edge clocks the next byte
        self.status = (data >> 4) as u8 & 1;
        if self.status == 0 {
            // the self-test writes 1F, 0F and expects F in the low 4 bits
            self.buff = if data & 0x0f != 0 {
                data as u8 & 0x0f
            } else {
                let b = self.data[self.idx % 16];
                self.idx += 1;
                b
            };
        }
    }
}

/// DCS sound board latches as the main CPU sees them (MAME dcs_audio_device
/// control_r / data_r / data_w), with just enough of the sound program
/// behind them to boot: commands are 16 bits sent high byte first, taken at
/// once; command 03E7h answers 0002h after 6 ms (seen in MAME); the rest
/// are sound calls with no reply.
pub struct Dcs {
    /// Bit 11: input latch empty, bit 10: output latch empty.
    latch_control: u16,
    output: u16,
    /// High byte of a command whose low byte has not come yet.
    pending_hi: Option<u8>,
    /// A reply and the cycle at which it appears.
    reply: Option<(u64, u16)>,
    /// Commands received (statistics / debugging).
    pub commands: Vec<u16>,
}

const INPUT_EMPTY: u16 = 0x0800;
const OUTPUT_EMPTY: u16 = 0x0400;
/// 6 ms at 6.25 MHz.
const REPLY_CYCLES: u64 = 37_500;
/// MAME's data_r: "If the cpu is reading empty data it is probably polling
/// so eat some cycles".
pub const EMPTY_READ_STALL: u64 = 4444;

impl Dcs {
    pub fn new() -> Self {
        Dcs { latch_control: INPUT_EMPTY | OUTPUT_EMPTY, output: 0, pending_hi: None, reply: None, commands: vec![] }
    }

    /// Sound CPU reset (I/O word 1 bit 4 set): drop latches and work.
    pub fn reset(&mut self) {
        self.latch_control = INPUT_EMPTY | OUTPUT_EMPTY;
        self.pending_hi = None;
        self.reply = None;
    }

    pub fn update(&mut self, now: u64) {
        if let Some((t, v)) = self.reply {
            if now >= t {
                self.reply = None;
                self.output = v;
                self.latch_control &= !OUTPUT_EMPTY;
            }
        }
    }

    pub fn control(&self) -> u16 {
        self.latch_control
    }

    /// Returns the value and whether the read found the latch empty.
    pub fn read(&mut self) -> (u16, bool) {
        let empty = self.latch_control & OUTPUT_EMPTY != 0;
        self.latch_control |= OUTPUT_EMPTY;
        (self.output & 0xff, empty)
    }

    pub fn write(&mut self, data: u16, now: u64) {
        let b = data as u8;
        let Some(hi) = self.pending_hi.take() else {
            self.pending_hi = Some(b);
            return;
        };
        let cmd = (hi as u16) << 8 | b as u16;
        self.commands.push(cmd);
        if cmd == 0x03e7 {
            self.reply = Some((now + REPLY_CYCLES, 0x0002));
        }
    }
}
