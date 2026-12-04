//! `umk3 play`: the game in a window, keyboard as the cabinet controls.
//!
//! With `--nvram F` the CMOS (credits, settings, audits, high scores) is
//! loaded from F and written back every few seconds and at exit.
//!
//! Inputs are sampled once a frame, when it has been scanned out (the same
//! point an input script applies them), so `--record` makes a script that
//! `run --inputs` / `compare --inputs` replay exactly.
//!
//! Keys (cabinet layout: top row HP BL HK, bottom row LP RN LK):
//!   P1  arrows move    Q HP  W BL  E HK   A LP  S RN  D LK   5 coin  1 start
//!   P2  I J K L move   U HP  O BL  P HK   7 LP  8 RN  9 LK   6 coin  2 start
//!   F2 test   F3 service coin   Tab fast-forward   Esc quit
//!
//! With `--recomp` the recompiled code runs where there is some.

use crate::audio::Audio;
use crate::input::{self, Cabinet, Pad, Recorder, Script};
use crate::wolfunit::Sound;
use crate::{apply_inputs, frame_end, load, recomp_or_exit, tick, Frame, Nvram, Opts, VIS_H, VIS_W};
use minifb::{Key, Scale, Window, WindowOptions};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const P1: [(Key, u16); 12] = [
    (Key::Up, Pad::UP),
    (Key::Down, Pad::DOWN),
    (Key::Left, Pad::LEFT),
    (Key::Right, Pad::RIGHT),
    (Key::Q, Pad::HP),
    (Key::W, Pad::BLOCK),
    (Key::E, Pad::HK),
    (Key::A, Pad::LP),
    (Key::S, Pad::RUN),
    (Key::D, Pad::LK),
    (Key::Key5, Pad::COIN),
    (Key::Key1, Pad::START),
];

const P2: [(Key, u16); 12] = [
    (Key::I, Pad::UP),
    (Key::K, Pad::DOWN),
    (Key::J, Pad::LEFT),
    (Key::L, Pad::RIGHT),
    (Key::U, Pad::HP),
    (Key::O, Pad::BLOCK),
    (Key::P, Pad::HK),
    (Key::Key7, Pad::LP),
    (Key::Key8, Pad::RUN),
    (Key::Key9, Pad::LK),
    (Key::Key6, Pad::COIN),
    (Key::Key2, Pad::START),
];

/// MAME midwunit screen: 8 MHz pixel clock, 506 x 289 = 54.7 Hz.
const FRAME_TIME: f64 = 506.0 * 289.0 / 8e6;

fn pad(w: &Window, keys: &[(Key, u16)]) -> Pad {
    Pad(keys.iter().filter(|(k, _)| w.is_key_down(*k)).fold(0, |a, (_, b)| a | b))
}

pub fn play(prog: &str, o: &Opts, record: Option<&str>, fast: bool) -> ExitCode {
    let Some(_) = o.gfx else {
        eprintln!("play needs --gfx (the graphics ROM image)");
        return ExitCode::FAILURE;
    };
    let (mut cpu, mut bus) = load(prog, o);
    let rc = recomp_or_exit(o);
    let mut frame = Frame::new(true);
    let mut script = o.inputs.map(Script::load);
    let mut recorder = record.map(Recorder::create);
    let mut nvram = o.nvram.map(|p| Nvram::new(p, &bus));
    let opts = WindowOptions { scale: Scale::X2, ..WindowOptions::default() };
    let mut window = match Window::new(if rc.is_some() { "UMK3 (Rust, recompiled)" } else { "UMK3 (Rust interpreter)" }, VIS_W, VIS_H, opts) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("window: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut audio = match (&bus.sound, Audio::open()) {
        (Sound::Dcs(_), Ok(a)) => Some(a),
        (Sound::Dcs(_), Err(e)) => {
            eprintln!("no sound: {e}");
            None
        }
        _ => {
            eprintln!("no sound: pass --snd (the sound ROM image, tools/prep_snd.py)");
            None
        }
    };
    let mut buf = vec![0u32; VIS_W * VIS_H];
    let period = Duration::from_secs_f64(FRAME_TIME);
    let mut next = Instant::now();
    let c8 = |v: u32| (v & 31) << 3 | (v & 31) >> 2;

    while window.is_open() && !window.is_key_down(Key::Escape) {
        // Run until a frame has been scanned out.
        let done = loop {
            tick(&mut cpu, &mut bus, &mut frame);
            if let Some(k) = frame_end(&mut frame, &cpu, &bus, o) {
                break k;
            }
            cpu.check_interrupt(&mut bus);
            // A recompiled run stops at the next video update, so a frame
            // still ends at a tick() above.
            let r = match rc.as_ref().filter(|r| r.lookup(cpu.pc).is_some()) {
                Some(r) => {
                    cpu.io_written = false;
                    let h = bus.horizon().min(cpu.next_video_cycle());
                    r.run(&mut cpu, &mut bus, h, u64::MAX);
                    cpu.take_fault().map_or(Ok(()), Err)
                }
                None => cpu.step(&mut bus),
            };
            if let Err(f) = r {
                eprintln!("stopped at frame {}: {f:?}", frame.count);
                return ExitCode::FAILURE;
            }
        };

        for (d, &i) in buf.iter_mut().zip(&frame.px) {
            let c = bus.palette[i as usize] as u32;
            *d = c8(c >> 10) << 16 | c8(c >> 5) << 8 | c8(c);
        }
        if let Sound::Dcs(d) = &mut bus.sound {
            let samples = d.take_samples();
            if let Some(a) = audio.as_mut() {
                a.push(&samples, d.sample_rate());
            }
        }
        if let Err(e) = window.update_with_buffer(&buf, VIS_W, VIS_H) {
            eprintln!("window: {e}");
            return ExitCode::FAILURE;
        }

        if script.is_some() {
            apply_inputs(&mut script, &mut bus, Some(done));
        } else {
            let cab = Cabinet { test: window.is_key_down(Key::F2), service: window.is_key_down(Key::F3) };
            let [a, b, c] = input::ports(pad(&window, &P1), pad(&window, &P2), cab);
            bus.ports[0] = a;
            bus.ports[1] = b;
            bus.ports[3] = c;
        }
        if let Some(r) = recorder.as_mut() {
            r.frame(done, [bus.ports[0], bus.ports[1], bus.ports[3]]);
        }
        // CMOS to disk every 5 s or so, if it changed.
        if done % 274 == 0 {
            if let Some(n) = nvram.as_mut() {
                n.save(&bus);
            }
        }

        // Real time, unless fast-forwarding.
        next += period;
        let now = Instant::now();
        if fast || window.is_key_down(Key::Tab) || next < now {
            next = now;
        } else {
            std::thread::sleep(next - now);
        }
    }
    if let Some(n) = nvram.as_mut() {
        n.save(&bus);
    }
    println!("{} frames", frame.count - 1);
    ExitCode::SUCCESS
}
