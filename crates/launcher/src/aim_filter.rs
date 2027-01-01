//! `input.gun_smoothing`: a camera gun's aim steadied (the Sinden's, on Windows). Held almost still,
//! its reports wander some 10 pixels from one to the next, and the crosshair with them. A "one
//! euro" filter: a low cutoff frequency while the gun is still, raised with its speed, so that
//! a fast move is followed without lag. Tuned on a recording of a real gun: 7.3 -> 0.9 pixels
//! between two reports of a gun held still, no added delay (under one 60 Hz report) on a sweep.

use std::time::Instant;

/// The cutoff of a gun held still (Hz), what its speed adds (Hz per pixel a second) and the
/// speed's own cutoff (Hz).
const STILL: f64 = 0.5;
const SPEED: f64 = 0.005;
const SPEED_CUTOFF: f64 = 1.0;

/// The pixels the tuning counts in: 0..65535 over a 1920x1080 screen.
const PIXELS: [f64; 2] = [1920.0 / 65535.0, 1080.0 / 65535.0];

#[derive(Default)]
pub struct AimFilter {
    last: Option<Instant>,
    at: [f64; 2],
    speed: [f64; 2],
}

fn weight(cutoff: f64, dt: f64) -> f64 {
    1.0 / (1.0 + 1.0 / (2.0 * std::f64::consts::PI * cutoff * dt))
}

impl AimFilter {
    /// The next aim starts anew (the screen lost).
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// A report's position (0..65535 each way) -> the steadied one.
    pub fn apply(&mut self, raw: [i32; 2], now: Instant) -> [i32; 2] {
        let raw: [f64; 2] = std::array::from_fn(|i| raw[i] as f64 * PIXELS[i]);
        let dt = self.last.map(|t| now.saturating_duration_since(t).as_secs_f64());
        self.last = Some(now);
        match dt.filter(|dt| *dt < 0.25) {
            None => {
                self.at = raw;
                self.speed = [0.0; 2];
            }
            Some(dt) => {
                let dt = dt.clamp(0.004, 0.05);
                let a = weight(SPEED_CUTOFF, dt);
                for i in 0..2 {
                    self.speed[i] += a * ((raw[i] - self.at[i]) / dt - self.speed[i]);
                }
                let b = weight(STILL + SPEED * self.speed[0].hypot(self.speed[1]), dt);
                for i in 0..2 {
                    self.at[i] += b * (raw[i] - self.at[i]);
                }
            }
        }
        std::array::from_fn(|i| (self.at[i] / PIXELS[i]).round() as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn run(aims: impl Iterator<Item = [f64; 2]>) -> Vec<[f64; 2]> {
        let (mut f, start) = (AimFilter::default(), Instant::now());
        aims.enumerate()
            .map(|(n, p)| {
                let raw = std::array::from_fn(|i| (p[i] / PIXELS[i]).round() as i32);
                let out = f.apply(raw, start + Duration::from_micros(16_667 * n as u64));
                std::array::from_fn(|i| out[i] as f64 * PIXELS[i])
            })
            .collect()
    }

    #[test]
    fn a_still_gun_is_steady() {
        let noise = [0.0, 8.0, -7.0, 3.0, -9.0, 6.0, -2.0, 9.0, -8.0];
        let out = run((0..180).map(|n| [960.0 + noise[n % 9], 540.0 + noise[(n + 4) % 9] / 2.0]));
        assert!(out.windows(2).skip(30).all(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]) < 2.0));
        assert!((out[179][0] - 960.0).abs() < 4.0);
    }

    #[test]
    fn a_fast_move_is_followed() {
        // still, 900 pixels in 9 reports (150 ms), still
        let x = |n: usize| 500.0 + 100.0 * (n.clamp(30, 39) - 30) as f64;
        let out = run((0..70).map(|n| [x(n), 540.0]));
        assert!(x(36) - out[36][0] < 150.0, "{}", out[36][0]);
        assert!((out[42][0] - 1400.0).abs() < 15.0, "{}", out[42][0]);
    }
}
