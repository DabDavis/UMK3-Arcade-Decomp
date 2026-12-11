//! `run --bot`: plays P1 from the game's RAM, frame by frame, and always wins.
//!
//! In a fight P1's health is put back to full every frame (so the CPU can
//! never win a round). P1 reads the CPU fighter's action word (proc +1F0h,
//! codes seen with input scripts on P1, see HANDOFF) and answers it: blocks
//! its attacks, uppercuts its jumps, throws or sweeps when it blocks, presses
//! on while it reels. The CPU's own code runs untouched and loses its rounds
//! to real hits, except that a round the CPU would draw untouched (a time-out
//! with both bars full loses for the 1-player side) gets its health -1 at
//! the end ("forced" in the output). Between fights the bot inserts coins and presses start / HP
//! to get through the attract, credits, select, tower and result screens.
//! On "choose your destiny" it moves right `tower` times first (--tower N,
//! 0 = the leftmost, Novice) and then picks.
//! UMK3_BOTWINS=N: after N matches won the pads are left alone (the bot loses,
//! and the continue screen, game over and attract go by).
//! Addresses are from symbols.txt. UMK3_BOTLOG=1 logs the CPU's actions and
//! the hits P1 takes.

use crate::input::{self, Cabinet, Pad};
use crate::wolfunit::Wolf;
use std::collections::VecDeque;

const GAME_STATE: u32 = 0x0106_0960;
const ROUND_END: u32 = 0x0106_22A0;
const CPU_SKILL: u32 = 0x0106_2270;
const TIMER_TENS: u32 = 0x0105_F330;
const TIMER_ONES: u32 = 0x0105_F340;
const P1: u32 = 0x0106_09A0; // player block; P2 is 0BB0h bits on
const P2: u32 = 0x0106_1550;
const STATE: u32 = 0x00; // player +0: 1 playing
const OBJ: u32 = 0x30; // long: the fighter's object
const PROC: u32 = 0x70; // long: the fighter's process
const CHAR: u32 = 0x90;
const HEALTH: u32 = 0xC0;
const WINS: u32 = 0xF0;
const FULL: u16 = 0xA6;
const XPOS: u32 = 0x90; // obj: integer x
const ACTION: u32 = 0x1F0; // proc: what the fighter is doing
const ATTACK: u32 = 0x350; // proc: attack id
const ATTACHED: u32 = 0x190; // proc: long, an object it owns (projectile...)

/// Fighter actions (proc +1F0h), from input scripts on P1.
mod act {
    pub const JUMP_UP: u16 = 0x30A;
    pub const JUMP_ANGLED: u16 = 0x308;
    pub const BLOCK: u16 = 0x700;
    pub const CROUCH_BLOCK: u16 = 0x701;
    pub const SWEEP: u16 = 0x105;
}

/// One step of a plan: hold `pad` (FWD/BACK resolved toward the CPU) for `frames`.
#[derive(Clone, Copy)]
struct Step {
    frames: u32,
    pad: u16,
}
const FWD: u16 = 1 << 14;
const BACK: u16 = 1 << 15;

const fn s(frames: u32, pad: u16) -> Step {
    Step { frames, pad }
}

const BLOCK: &[Step] = &[s(10, Pad::BLOCK)];
const LOW_BLOCK: &[Step] = &[s(10, Pad::DOWN | Pad::BLOCK)];
const UPPERCUT: &[Step] = &[s(3, Pad::DOWN), s(6, Pad::DOWN | Pad::HP), s(14, 0)];
const THROW: &[Step] = &[s(6, FWD | Pad::LP), s(10, 0)];
const SWEEP: &[Step] = &[s(6, BACK | Pad::HK), s(16, 0)];
const PRESS: &[Step] = &[s(5, Pad::HP), s(5, 0), s(5, Pad::HP), s(5, 0), s(3, Pad::DOWN), s(6, Pad::DOWN | Pad::HP), s(10, 0)];
const POKE: &[Step] = &[s(5, Pad::HK), s(12, 0)];
const WALK: &[Step] = &[s(6, FWD)];

fn plan_name(p: &[Step]) -> &'static str {
    let all: [(&[Step], &str); 8] = [
        (BLOCK, "block"),
        (LOW_BLOCK, "low_block"),
        (UPPERCUT, "uppercut"),
        (THROW, "throw"),
        (SWEEP, "sweep"),
        (PRESS, "press"),
        (POKE, "poke"),
        (WALK, "walk"),
    ];
    all.iter().find(|(q, _)| std::ptr::eq(*q, p)).map_or("?", |a| a.1)
}

pub struct Bot {
    plan: VecDeque<Step>,
    /// Start of the last menu press (held 6 frames, like the input scripts').
    menu_press: u64,
    last_state: u16,
    log: bool,
    last_action: u16,
    turn: u32,
    last_attached: u32,
    defending: bool,
    last_keys: [u16; 6],
    plan_kind: &'static [Step],
    /// Towers to move right on "choose your destiny" (game_state 0Dh).
    tower: u64,
    /// Frame the current game_state started (choose your destiny 0Dh, the 0Bh wait).
    destiny_start: u64,
    /// Matches left to win (UMK3_BOTWINS), then hands off.
    wins_left: Option<u32>,
}

fn word(bus: &Wolf, a: u32) -> u16 {
    bus.ram[((a - 0x0100_0000) >> 4) as usize]
}

fn long(bus: &Wolf, a: u32) -> u32 {
    word(bus, a) as u32 | (word(bus, a + 16) as u32) << 16
}

/// A pointer into main RAM (01000000.., 16 bits per word).
fn ram_ptr(bus: &Wolf, a: u32) -> bool {
    a >= 0x0100_0000 && (((a - 0x0100_0000) >> 4) as usize) < bus.ram.len() - 0x400
}

impl Bot {
    pub fn new(tower: u64) -> Self {
        Bot {
            plan: VecDeque::new(),
            menu_press: 0,
            last_state: 0xFFFF,
            log: std::env::var_os("UMK3_BOTLOG").is_some(),
            last_action: 0,
            turn: 0,
            last_attached: 0,
            defending: false,
            last_keys: [0; 6],
            plan_kind: WALK,
            tower,
            destiny_start: 0,
            wins_left: std::env::var("UMK3_BOTWINS").ok().and_then(|v| v.parse().ok()),
        }
    }

    /// Called once per frame, after the frame is scanned out; sets the ports.
    pub fn frame(&mut self, bus: &mut Wolf, frame: u64) {
        let state = word(bus, GAME_STATE);
        if state != self.last_state {
            println!("bot: frame {frame} game_state {state:X}");
            if state == 5 {
                println!(
                    "bot: round over: wins {}-{}, health {:X}-{:X}, chars {:X} vs {:X}, cpu_skill {}",
                    word(bus, P1 + WINS),
                    word(bus, P2 + WINS),
                    word(bus, P1 + HEALTH),
                    word(bus, P2 + HEALTH),
                    word(bus, P1 + CHAR),
                    word(bus, P2 + CHAR),
                    word(bus, CPU_SKILL)
                );
                if word(bus, P1 + WINS) == 2 {
                    self.wins_left = self.wins_left.map(|n| n.saturating_sub(1));
                }
            }
            self.last_state = state;
            self.plan.clear();
            self.destiny_start = frame;
        }
        if self.log {
            let k = [word(bus, ROUND_END), word(bus, P1 + WINS), word(bus, P2 + WINS), word(bus, P1 + HEALTH), word(bus, P2 + HEALTH), word(bus, P1 + STATE)];
            if k != self.last_keys {
                println!("botlog: {frame} round_end {:X} wins {}-{} health {:X}-{:X} p1_state {:X}", k[0], k[1], k[2], k[3], k[4], k[5]);
                self.last_keys = k;
            }
        }
        let p1 = match state {
            _ if self.wins_left == Some(0) => Pad(0),
            2 => self.fight(bus, frame),
            // State 0Bh is also Shao Kahn's defeat (kahn_crumble): a start there cuts
            // the ending short, so wait 1800 frames in it first (session 79).
            0xB if frame < self.destiny_start + 1800 => Pad(0),
            // Attract, credits, game over: coin, then start.
            1 | 3 | 0xB => match frame % 120 {
                0..6 => Pad(Pad::COIN),
                60..66 => Pad(Pad::START),
                _ => Pad(0),
            },
            // Choose your destiny: from 40 frames in, right (6 frames) every 20
            // frames `tower` times, then HP as below (tower 0: HP at once, as before).
            0xD if self.tower > 0 && frame < self.destiny_start + 40 + 20 * self.tower => {
                let t = frame.saturating_sub(self.destiny_start + 40);
                self.menu_press = frame;
                Pad(if frame >= self.destiny_start + 40 && t % 20 < 6 { Pad::RIGHT } else { 0 })
            }
            // Everything else (select, tower, versus, results, initials,
            // kode entry...): press HP now and then.
            _ => {
                if frame >= self.menu_press + 30 {
                    self.menu_press = frame;
                }
                Pad(if frame < self.menu_press + 6 { Pad::HP } else { 0 })
            }
        };
        let [a, b, c] = input::ports(p1, Pad(0), Cabinet::default());
        bus.ports[0] = a;
        bus.ports[1] = b;
        bus.ports[3] = c;
    }

    fn fight(&mut self, bus: &mut Wolf, frame: u64) -> Pad {
        let playing = word(bus, P1 + STATE) == 1;
        let health = ((P1 + HEALTH - 0x0100_0000) >> 4) as usize;
        let hit = FULL.saturating_sub(bus.ram[health]);
        if playing && hit > 0 {
            bus.ram[health] = FULL;
        }
        // A time-out with both bars full is a loss for the 1-player side (seen:
        // p1 state 0, game over). If the CPU is still untouched near the end,
        // take one point so the time-out goes to P1, and say so.
        let p2h = ((P2 + HEALTH - 0x0100_0000) >> 4) as usize;
        if playing && word(bus, TIMER_TENS) == 0 && word(bus, TIMER_ONES) <= 3 && bus.ram[p2h] >= FULL && word(bus, ROUND_END) == 0 {
            bus.ram[p2h] = FULL - 1;
            println!("bot: frame {frame} forced: CPU untouched at the time-out, its health set to {:X}", FULL - 1);
        }
        let (o1, o2, cpu) = (long(bus, P1 + OBJ), long(bus, P2 + OBJ), long(bus, P2 + PROC));
        if !playing || !ram_ptr(bus, o1) || !ram_ptr(bus, o2) || !ram_ptr(bus, cpu) {
            return Pad(0);
        }
        let (action, attack) = (word(bus, cpu + ACTION), word(bus, cpu + ATTACK));
        let (x1, x2) = (word(bus, o1 + XPOS) as i16 as i32, word(bus, o2 + XPOS) as i16 as i32);
        let dx = (x2 - x1).abs();
        let changed = action != self.last_action;
        if self.log {
            if changed {
                println!("botlog: {frame} cpu action {action:X} attack {attack:X} dx {dx:X}");
            }
            let att_obj = long(bus, cpu + ATTACHED);
            if att_obj != self.last_attached {
                println!("botlog: {frame} cpu attached_obj {att_obj:08X} dx {dx:X}");
                self.last_attached = att_obj;
            }
            if hit > 0 {
                println!("botlog: {frame} p1 hit -{hit:X} by action {action:X} attack {attack:X} dx {dx:X}");
            }
        }
        self.last_action = action;
        match word(bus, ROUND_END) {
            0 => {}
            // Finish him: walk up and hit.
            3 => {
                if self.plan.is_empty() {
                    self.plan.extend(if dx > 0x40 { WALK } else { POKE });
                }
                return self.step(x2 > x1);
            }
            _ => return Pad(0),
        }
        // The CPU's action decides whether to defend.
        let hi = action >> 8;
        let defend: Option<&'static [Step]> = match action {
            act::SWEEP if dx < 0x60 => Some(LOW_BLOCK),
            _ if hi == 1 && dx < 0x58 => Some(BLOCK),
            // Specials and their kin (projectiles, teleports, jump kicks).
            _ if hi == 6 && dx < 0xC0 => Some(BLOCK),
            act::JUMP_UP | act::JUMP_ANGLED if dx < 0x50 => Some(UPPERCUT),
            _ if hi == 2 && dx < 0x50 => Some(UPPERCUT),
            _ => None,
        };
        // Defend for as long as the threat lasts: a new threat (or one that
        // finds the bot attacking) replaces the plan.
        match defend {
            Some(p) if changed || !self.defending => {
                self.plan.clear();
                self.plan.extend(p);
                self.plan_kind = p;
                self.defending = true;
            }
            Some(p) if self.plan.is_empty() => self.plan.extend(p),
            Some(_) => {}
            None => {
                if self.defending && !std::ptr::eq(self.plan_kind, UPPERCUT) {
                    self.plan.clear();
                }
                self.defending = false;
            }
        }
        if self.plan.is_empty() {
            self.turn += 1;
            let p: &[Step] = match action {
                // Up close the CPU throws first unless we do.
                _ if dx < 0x28 && hi != 5 => THROW,
                act::BLOCK | act::CROUCH_BLOCK if dx < 0x38 => THROW,
                _ if hi == 5 && dx < 0x48 => PRESS,
                _ if dx < 0x48 => match self.turn % 4 {
                    0 => PRESS,
                    1 => POKE,
                    2 => UPPERCUT,
                    _ => THROW,
                },
                _ => WALK,
            };
            if self.log {
                let me = long(bus, P1 + PROC);
                let me = if ram_ptr(bus, me) { word(bus, me + ACTION) } else { 0 };
                println!("botlog: {frame} plan {} vs action {action:X} dx {dx:X} p1 action {me:X}", plan_name(p));
            }
            self.plan.extend(p);
            self.plan_kind = p;
        }
        self.step(x2 > x1)
    }

    /// The current plan step's pad, FWD/BACK resolved.
    fn step(&mut self, cpu_right: bool) -> Pad {
        let Some(st) = self.plan.front_mut() else { return Pad(0) };
        let (fwd, back) = if cpu_right { (Pad::RIGHT, Pad::LEFT) } else { (Pad::LEFT, Pad::RIGHT) };
        let mut p = st.pad & !(FWD | BACK);
        if st.pad & FWD != 0 {
            p |= fwd;
        }
        if st.pad & BACK != 0 {
            p |= back;
        }
        st.frames -= 1;
        if st.frames == 0 {
            self.plan.pop_front();
        }
        Pad(p)
    }
}
