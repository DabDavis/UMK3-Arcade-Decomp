//! Live sound output for `umk3 play` (cpal): the DCS board's samples,
//! resampled to the device rate and queued for the output callback.
//!
//! The emulator runs on its own frame clock, so the queue is kept short: if
//! it grows past `MAX_QUEUE` (fast-forward, clock drift) the oldest samples
//! are dropped; if it runs dry the callback plays silence.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

/// Seconds of sound queued at most.
const MAX_QUEUE: f64 = 0.15;
/// Output gain (the DCS mix peaks well below full scale).
const GAIN: f32 = 2.0;

pub struct Audio {
    _stream: cpal::Stream,
    queue: Arc<Mutex<VecDeque<f32>>>,
    out_rate: f64,
    /// Resampler: position between `prev` and the next input sample.
    phase: f64,
    prev: f32,
}

impl Audio {
    pub fn open() -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or("no audio output device")?;
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        let channels = config.channels() as usize;
        let out_rate = config.sample_rate().0 as f64;
        let queue = Arc::new(Mutex::new(VecDeque::<f32>::new()));
        let q = queue.clone();
        let err = |e| eprintln!("audio: {e}");
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => device.build_output_stream(
                &config.into(),
                move |out: &mut [f32], _| fill(out, channels, &q, |v| v),
                err,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_output_stream(
                &config.into(),
                move |out: &mut [i16], _| fill(out, channels, &q, |v| (v * 32767.0) as i16),
                err,
                None,
            ),
            f => return Err(format!("unsupported sample format {f:?}")),
        }
        .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Audio { _stream: stream, queue, out_rate, phase: 0.0, prev: 0.0 })
    }

    /// Queue samples produced at `in_rate` Hz (linear interpolation).
    pub fn push(&mut self, samples: &[i16], in_rate: f64) {
        let step = in_rate / self.out_rate;
        let mut out = Vec::with_capacity((samples.len() as f64 / step) as usize + 2);
        for &s in samples {
            let cur = s as f32 / 32768.0 * GAIN;
            while self.phase < 1.0 {
                out.push(self.prev + (cur - self.prev) * self.phase as f32);
                self.phase += step;
            }
            self.phase -= 1.0;
            self.prev = cur;
        }
        let mut q = self.queue.lock().unwrap();
        q.extend(out);
        let max = (self.out_rate * MAX_QUEUE) as usize;
        if q.len() > max {
            let excess = q.len() - max / 2;
            q.drain(..excess);
        }
    }
}

fn fill<T: Copy>(out: &mut [T], channels: usize, q: &Mutex<VecDeque<f32>>, conv: impl Fn(f32) -> T) {
    let mut q = q.lock().unwrap();
    for frame in out.chunks_mut(channels) {
        let v = conv(q.pop_front().unwrap_or(0.0).clamp(-1.0, 1.0));
        frame.fill(v);
    }
}
