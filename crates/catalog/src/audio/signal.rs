use super::{Assessment, Reason, Speech, Window};
use rustfft::{Fft, FftPlanner, num_complex::Complex32};
use std::sync::Arc;

pub(super) const RATE: usize = 16000;
const FRAME: usize = RATE / 10;
const SILENCE: f32 = 1e-6;

pub(super) struct Analyzer {
    fft: Arc<dyn Fft<f32>>,
    hann: Vec<f32>,
    bins: Vec<Complex32>,
    scratch: Vec<Complex32>,
}

impl Analyzer {
    pub fn new() -> Self {
        let fft = FftPlanner::new().plan_fft_forward(FRAME);
        Self {
            hann: (0..FRAME)
                .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FRAME as f32).cos())
                .collect(),
            bins: vec![Complex32::default(); FRAME],
            scratch: vec![Complex32::default(); fft.get_inplace_scratch_len()],
            fft,
        }
    }

    pub fn window(&mut self, start_ms: i64, samples: &[[f32; 2]]) -> Window {
        let mut reasons = Vec::new();
        let mut active = 0;
        let mut voiced = 0;
        let mut noisy = 0;
        let mut rumble = 0;
        let mut hum = [0; 4];
        let mut quietest = f32::INFINITY;
        let mut loudest = 0_f32;
        let mut clipped = 0;
        for frame in samples.chunks(FRAME) {
            let energy =
                |ch: usize| frame.iter().map(|s| s[ch].powi(2)).sum::<f32>() / frame.len() as f32;
            let powers = [energy(0), energy(1)];
            let ch = usize::from(powers[1] > powers[0]);
            clipped += frame
                .iter()
                .filter(|s| s[0].abs().max(s[1].abs()) >= 0.995)
                .count();
            loudest = loudest.max(powers[ch]);
            if frame.len() < FRAME {
                continue;
            }
            quietest = quietest.min(powers[ch]);
            if powers[ch] < SILENCE {
                continue;
            }
            active += 1;
            for ((bin, s), weight) in self.bins.iter_mut().zip(frame).zip(&self.hann) {
                *bin = Complex32::new(s[ch] * weight, 0.);
            }
            self.fft
                .process_with_scratch(&mut self.bins, &mut self.scratch);
            let mut p = [0.; FRAME / 2];
            for (power, bin) in p.iter_mut().zip(&self.bins) {
                *power = bin.norm_sqr();
            }
            let total = p[1..].iter().sum::<f32>();
            let low = p[1..16].iter().sum::<f32>();
            let mut mains = false;
            for (count, k) in hum.iter_mut().zip([5, 6, 10, 12]) {
                // A stable line with a narrow skirt, unlike turbulence.
                if p[k] > 0.08 * total
                    && p[k] > 2. * p[k - 1].max(p[k + 1])
                    && p[k] > 8. * (p[k - 2] + p[k + 2])
                {
                    *count += 1;
                    mains = true;
                }
            }
            if !mains && low > 0.35 * total {
                rumble += 1;
            }

            let band = &p[16..400];
            let voice = band.iter().sum::<f32>();
            let high = &p[400..750];
            let high_power = high.iter().sum::<f32>();
            let occupied = high.iter().filter(|&&v| v > high_power * 0.0005).count();
            if occupied >= 180 && high_power > 0.045 * total {
                noisy += 1;
            }

            // Require multiple separated spectral peaks and syllabic variation.
            let peaks = band
                .windows(5)
                .filter(|b| {
                    b[2] > 0.035 * voice && b[2] > b[1].max(b[3]) && b[2] > 3. * b[0].max(b[4])
                })
                .count();
            if peaks >= 2 && voice > 0.1 * total {
                voiced += 1;
            }
        }
        let frames = samples.len() / FRAME;
        if loudest < SILENCE {
            reasons.push(Reason::Silence);
        } else {
            if clipped >= 3 {
                reasons.push(Reason::Clipping);
            }
            if rumble >= 2 {
                reasons.push(Reason::Wind);
            }
            if frames >= 3 && hum.iter().any(|n| n * 10 >= 7 * frames) {
                reasons.push(Reason::Hum);
            }
            if frames >= 3 && noisy * 10 >= 7 * frames {
                reasons.push(Reason::Noise);
            }
        }
        let speech = if loudest < SILENCE && frames > 0 {
            Speech::Absent
        } else if voiced >= 3 && voiced * 2 >= active && loudest > 1.8 * quietest {
            Speech::Likely
        } else {
            reasons.push(Reason::Ambiguous);
            Speech::Unknown
        };
        let clarity = (speech == Speech::Likely).then(|| {
            let mut score: f32 = 1.;
            for reason in &reasons {
                score -= match reason {
                    Reason::Noise | Reason::Clipping => 0.4,
                    Reason::Wind => 0.3,
                    Reason::Hum => 0.2,
                    _ => 0.,
                };
            }
            score.max(0.)
        });
        Window {
            start_ms,
            end_ms: start_ms + (samples.len() * 1000).div_ceil(RATE) as i64,
            assessment: Assessment {
                speech,
                clarity,
                uncertain: speech == Speech::Unknown
                    || frames < 5
                    || (speech == Speech::Likely && voiced < 5),
                reasons,
            },
        }
    }
}
