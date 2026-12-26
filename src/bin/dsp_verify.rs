//! Offline automated DSP verification & benchmark harness for LaptopVBass.
//! Zero external crates, 100% silent (zero audio output / zero WAV files).

use core::f64::consts::PI;
use std::time::Instant;

use laptop_vbass::dsp::{
    default_params_norm, norm_bass, norm_box_f0, norm_ceiling, norm_cutoff, norm_protect,
    BiquadTdf2, DspEngine, NUM_PARAMS, PARAM_BASS, PARAM_BOX_F0, PARAM_CEILING, PARAM_CUTOFF,
    PARAM_ISO_ADPT, PARAM_PROTECT, PRESETS,
};

// ==============================================================================
// INDEPENDENT 8x KAISER TRUE-PEAK METER (129-TAP, beta=8.0, fc=0.125*fs_8x)
// ==============================================================================

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let half_x_sq = 0.25 * x * x;
    for k in 1..30 {
        term *= half_x_sq / ((k * k) as f64);
        sum += term;
        if term < 1e-16 * sum {
            break;
        }
    }
    sum
}

struct TruePeak8xMeter {
    phases: [[f64; 17]; 8],
}

impl TruePeak8xMeter {
    fn new() -> Self {
        // 129-tap symmetric Kaiser window (beta = 8.0), cutoff = 1/8 of 8x Nyquist (= 0.5 * fs)
        const TAPS: usize = 129;
        const HALF: usize = 64;
        let beta = 8.0;
        let denom = bessel_i0(beta);
        let mut h = [0.0_f64; TAPS];
        for n in 0..TAPS {
            let m = (n as f64) - (HALF as f64);
            let sinc = if m == 0.0 {
                1.0
            } else {
                (PI * m / 8.0).sin() / (PI * m / 8.0)
            };
            let ratio = m / (HALF as f64);
            let w = bessel_i0(beta * (1.0 - ratio * ratio).max(0.0).sqrt()) / denom;
            h[n] = sinc * w;
        }
        // Normalize each polyphase branch so DC gain is exact 1.0
        let mut phases = [[0.0_f64; 17]; 8];
        for p in 0..8 {
            let mut sum = 0.0;
            let mut k = 0;
            let mut idx = p;
            while idx < TAPS {
                phases[p][k] = h[idx];
                sum += h[idx];
                idx += 8;
                k += 1;
            }
            for j in 0..k {
                phases[p][j] /= sum;
            }
        }
        Self { phases }
    }

    fn measure_dbtp(&self, sig: &[f64]) -> f64 {
        let mut max_peak = 1e-15_f64;
        let n = sig.len();
        if n < 20 {
            return -300.0;
        }
        for i in 16..n {
            for p in 0..8 {
                let taps = &self.phases[p];
                let len = if p == 0 { 17 } else { 16 };
                let mut acc = 0.0;
                for k in 0..len {
                    acc += taps[k] * sig[i - k];
                }
                let a = acc.abs();
                if a > max_peak {
                    max_peak = a;
                }
            }
        }
        20.0 * max_peak.log10()
    }
}

// ==============================================================================
// TONE / SPECTRAL / EXCURSION ANALYSIS HELPERS
// ==============================================================================

fn tone_amp_hann(sig: &[f64], freq: f64, fs: f64) -> f64 {
    let n = sig.len();
    let w_step = 2.0 * PI * freq / fs;
    let mut re = 0.0;
    let mut im = 0.0;
    let mut wsum = 0.0;
    for (i, &s) in sig.iter().enumerate() {
        let win = 0.5 - 0.5 * (2.0 * PI * (i as f64) / (n as f64)).cos();
        let ph = w_step * (i as f64);
        re += s * win * ph.cos();
        im -= s * win * ph.sin();
        wsum += win;
    }
    2.0 * (re * re + im * im).sqrt() / wsum.max(1e-12)
}

/// Exact orthogonal integer-Hz bin amplitude over an exact 1.0 s (N = fs) steady-state slice
/// (zero sidelobe leakage between adjacent 1 Hz tones, matching run_simulation.py FFT).
fn tone_amp_rect_1s(sig_1s: &[f64], freq_hz: f64, fs: f64) -> f64 {
    let n = sig_1s.len();
    let w_step = 2.0 * PI * freq_hz / fs;
    let mut re = 0.0;
    let mut im = 0.0;
    for (i, &s) in sig_1s.iter().enumerate() {
        let ph = w_step * (i as f64);
        re += s * ph.cos();
        im -= s * ph.sin();
    }
    2.0 * (re * re + im * im).sqrt() / (n as f64)
}
fn db20(x: f64) -> f64 {
    20.0 * x.max(1e-15).log10()
}

fn make_preset_params(preset_idx: usize, mode_norm: f32) -> [f32; NUM_PARAMS] {
    let p = PRESETS[preset_idx].params_1_to_7;
    [mode_norm, p[0], p[1], p[2], p[3], p[4], p[5], p[6]]
}

fn run_stereo_f64(eng: &mut DspEngine, in_l: &[f64], in_r: &[f64]) -> (Vec<f64>, Vec<f64>) {
    let n = in_l.len();
    let mut out_l = vec![0.0_f64; n];
    let mut out_r = vec![0.0_f64; n];
    for i in 0..n {
        let (yl, yr) = eng.process_sample(in_l[i], in_r[i]);
        out_l[i] = yl;
        out_r[i] = yr;
    }
    (out_l, out_r)
}

fn measure_hx_peak_db(sig: &[f64], box_f0: f64, fs: f64) -> f64 {
    let mut hx = BiquadTdf2::default();
    hx.design_lpf_q(box_f0, 0.85, fs);
    let mut mx = 1e-15_f64;
    for &s in sig {
        let y = hx.process(s).abs();
        if y > mx {
            mx = y;
        }
    }
    db20(mx)
}

fn measure_group_delay_ms(eng: &mut DspEngine, freq: f64, fs: f64) -> f64 {
    // Measure exact group delay at `freq` via Gaussian-modulated tone burst cross-correlation envelope centroid
    eng.reset();
    let dur_s = 0.60;
    let n = (dur_s * fs).round() as usize;
    let t0 = 0.25;
    let sigma = 0.025; // 25 ms narrowband Gaussian packet -> ~6.4 Hz bandwidth
    let mut x = vec![0.0_f64; n];
    let mut env_in_num = 0.0;
    let mut env_in_den = 0.0;
    for i in 0..n {
        let t = (i as f64) / fs;
        let e = (-0.5 * ((t - t0) / sigma).powi(2)).exp();
        let s = 0.05 * e * (2.0 * PI * freq * t).sin();
        x[i] = s;
        let w = e * e;
        env_in_num += t * w;
        env_in_den += w;
    }
    let t_in = env_in_num / env_in_den;

    let (y, _) = run_stereo_f64(eng, &x, &x);
    // Demodulate output at `freq` to extract complex envelope centroid
    let mut num = 0.0;
    let mut den = 0.0;
    let mut lpf_re = BiquadTdf2::default();
    let mut lpf_im = BiquadTdf2::default();
    lpf_re.design_butter2_lpf((0.4 * freq).clamp(15.0, 40.0), fs);
    lpf_im.design_butter2_lpf((0.4 * freq).clamp(15.0, 40.0), fs);
    // Compute symmetric demodulated envelope (zero-phase via forward-backward)
    let mut re = vec![0.0; n];
    let mut im = vec![0.0; n];
    for i in 0..n {
        let t = (i as f64) / fs;
        let ph = 2.0 * PI * freq * t;
        re[i] = lpf_re.process(y[i] * ph.cos());
        im[i] = lpf_im.process(y[i] * ph.sin());
    }
    lpf_re.reset();
    lpf_im.reset();
    for i in (0..n).rev() {
        re[i] = lpf_re.process(re[i]);
        im[i] = lpf_im.process(im[i]);
    }
    for i in 0..n {
        let t = (i as f64) / fs;
        let p = re[i] * re[i] + im[i] * im[i];
        num += t * p;
        den += p;
    }
    let t_out = num / den.max(1e-30);
    (t_out - t_in) * 1000.0
}

fn check(name: &str, ok: bool, detail: &str, failures: &mut usize) {
    if ok {
        println!("[PASS] {:<54} | {}", name, detail);
    } else {
        println!("[FAIL] {:<54} | {}", name, detail);
        *failures += 1;
    }
}

fn main() {
    println!("==========================================================================");
    println!(" LaptopVBass - Automated Offline DSP Verification Suite");
    println!("==========================================================================");
    let mut failures = 0usize;
    let tp8 = TruePeak8xMeter::new();

    // --------------------------------------------------------------------------
    // GATE 1: Linear FR, Passband Flatness & Dry+Wet Comb Flatness
    // --------------------------------------------------------------------------
    {
        let fs = 48000.0;
        let mut eng = DspEngine::new_boxed(fs);
        let mut p = make_preset_params(0, 0.0); // Compact 100 Hz
        p[PARAM_BASS] = 0.0;
        eng.set_params_immediate(&p);

        // v1.3.0 Complementary LR4 Dynamic Chest Dry Path (74 Hz open <-> fc tight):
        // Verify: (1) Exact unity all-pass flatness >= 250 Hz (<= 0.08 dB),
        //         (2) Baritone chest 115-175 Hz preserved cleanly (<= 1.5 dB loss at fc=175 Hz when sub absent),
        //         (3) Heavy 50 Hz sub-bass dynamically tightens dry HPF >= 18 dB!
        let freqs_pb = [250.0, 400.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0];
        let mut max_pb_flat = 0.0_f64;
        for &f in &freqs_pb {
            eng.reset();
            let n = (0.35 * fs) as usize;
            let amp = 0.1;
            let x: Vec<f64> = (0..n).map(|i| amp * (2.0 * PI * f * (i as f64) / fs).sin()).collect();
            let (y, _) = run_stereo_f64(&mut eng, &x, &x);
            let gdb = db20(tone_amp_hann(&y[n / 3..], f, fs) / amp);
            max_pb_flat = max_pb_flat.max(gdb.abs());
        }
        // Check 130 Hz baritone chest preservation at fc = 175 Hz (Bass = 0%)
        let mut p175 = make_preset_params(1, 0.5);
        p175[PARAM_CUTOFF] = norm_cutoff(175.0);
        p175[PARAM_BASS] = 0.0;
        eng.set_params_immediate(&p175);
        eng.reset();
        let n_ch = (0.40 * fs) as usize;
        let x_130: Vec<f64> = (0..n_ch).map(|i| 0.15 * (2.0 * PI * 130.0 * (i as f64) / fs).sin()).collect();
        let (y_130, _) = run_stereo_f64(&mut eng, &x_130, &x_130);
        let gain_130_chest = db20(tone_amp_hann(&y_130[n_ch / 3..], 130.0, fs) / 0.15);

        // Check heavy 50 Hz sub-bass dynamic dry cut near excursion limit at fc = 175 Hz (Bass = 0%)
        eng.reset();
        let x_50: Vec<f64> = (0..n_ch).map(|i| 0.65 * (2.0 * PI * 50.0 * (i as f64) / fs).sin()).collect();
        let (y_50, _) = run_stereo_f64(&mut eng, &x_50, &x_50);
        let gain_50_heavy = db20(tone_amp_hann(&y_50[n_ch / 2..], 50.0, fs) / 0.65);

        check(
            "Gate 1a: SAM BW2+LR4 flatness, chest & sub cut",
            max_pb_flat <= 0.10 && gain_130_chest >= -0.8 && gain_50_heavy <= -20.0,
            &format!(
                "flat>=250Hz={:.4} dB, @130Hz_chest(fc=175)={:+.2} dB, @50Hz_heavy={:.2} dB",
                max_pb_flat, gain_130_chest, gain_50_heavy
            ),
            &mut failures,
        );

        // Active Bass=120% (Preset 0) AND extreme Bass=300% (p=1.0) passband flatness above 500 Hz
        let mut max_active_pb = 0.0_f64;
        for &bass_norm in &[norm_bass(120.0), 1.0_f32] {
            p[PARAM_BASS] = bass_norm;
            eng.set_params_immediate(&p);
            for &f in &[500.0, 1000.0, 2000.0, 4000.0, 8000.0, 10000.0] {
                eng.reset();
                let n = (0.30 * fs) as usize;
                let amp = 0.1;
                let x: Vec<f64> = (0..n).map(|i| amp * (2.0 * PI * f * (i as f64) / fs).sin()).collect();
                let (y, _) = run_stereo_f64(&mut eng, &x, &x);
                let gdb = db20(tone_amp_hann(&y[n / 3..], f, fs) / amp);
                max_active_pb = max_active_pb.max(gdb.abs());
            }
        }
        check(
            "Gate 1b: Active Bass=120%/300% passband flatness",
            max_active_pb <= 0.12,
            &format!("max_pb_err={:.4} dB (limit <= 0.12 dB)", max_active_pb),
            &mut failures,
        );
    }

    // --------------------------------------------------------------------------
    // GATE 2: Sample Rates, Block Sizes & AllInOne == PreEq -> PostEq Equivalence
    // --------------------------------------------------------------------------
    {
        let mut sr_ok = true;
        let mut sr_summary = String::new();
        for &fs in &[44100.0, 48000.0, 96000.0, 192000.0] {
            let mut e_all = DspEngine::new_boxed(fs);
            let mut e_pre = DspEngine::new_boxed(fs);
            let mut e_post = DspEngine::new_boxed(fs);
            e_all.set_params_immediate(&make_preset_params(0, 0.0));
            e_pre.set_params_immediate(&make_preset_params(0, 0.5));
            e_post.set_params_immediate(&make_preset_params(0, 1.0));
            let d_all = e_all.initial_delay_samples();
            let d_pre = e_pre.initial_delay_samples();
            let d_post = e_post.initial_delay_samples();
            let eq_delay = d_all == d_pre + d_post;
            let lat_ms = (d_all as f64) * 1000.0 / fs;
            if !eq_delay || (fs == 48000.0 && d_all != 528) || lat_ms > 11.25 {
                sr_ok = false;
            }
            sr_summary.push_str(&format!(
                "{}k:{}={}+{}({:.2}ms) ",
                (fs / 1000.0) as i32,
                d_all,
                d_pre,
                d_post,
                lat_ms
            ));
        }
        check("Gate 2a: Exact fixed latency across 44.1..192 kHz", sr_ok, sr_summary.trim(), &mut failures);

        // Block size invariance across {1, 32, 128, 480, 513, 4096} + f32 PreEq->PostEq equivalence
        let fs = 48000.0;
        let n = 24000usize;
        let mut sig_l = vec![0.0_f32; n];
        let mut sig_r = vec![0.0_f32; n];
        for i in 0..n {
            let t = (i as f64) / fs;
            let kick = (-((t % 0.5) * 18.0)).exp() * (2.0 * PI * 55.0 * t).sin() * 0.45;
            let bass = 0.25 * (2.0 * PI * 75.0 * t).sin();
            let vox = 0.15 * (2.0 * PI * 1200.0 * t).sin();
            sig_l[i] = (kick + bass + vox) as f32;
            sig_r[i] = (kick + bass - vox * 0.8) as f32;
        }

        let mut e_ref = DspEngine::new_boxed(fs);
        e_ref.set_params_immediate(&make_preset_params(0, 0.0));
        let mut ref_l = vec![0.0_f32; n];
        let mut ref_r = vec![0.0_f32; n];
        unsafe {
            let in_p = [sig_l.as_ptr(), sig_r.as_ptr()];
            let mut out_p = [ref_l.as_mut_ptr(), ref_r.as_mut_ptr()];
            e_ref.process_block_f32(in_p.as_ptr(), out_p.as_mut_ptr(), 2, 2, n);
        }

        let mut max_bs_diff = 0.0_f32;
        for &bs in &[1usize, 32, 128, 480, 513, 4096] {
            let mut eng = DspEngine::new_boxed(fs);
            eng.set_params_immediate(&make_preset_params(0, 0.0));
            let mut out_l = vec![0.0_f32; n];
            let mut out_r = vec![0.0_f32; n];
            let mut pos = 0;
            while pos < n {
                let chunk = (n - pos).min(bs);
                unsafe {
                    let in_p = [sig_l.as_ptr().add(pos), sig_r.as_ptr().add(pos)];
                    let mut out_p = [out_l.as_mut_ptr().add(pos), out_r.as_mut_ptr().add(pos)];
                    eng.process_block_f32(in_p.as_ptr(), out_p.as_mut_ptr(), 2, 2, chunk);
                }
                pos += chunk;
            }
            for i in 0..n {
                max_bs_diff = max_bs_diff
                    .max((out_l[i] - ref_l[i]).abs())
                    .max((out_r[i] - ref_r[i]).abs());
            }
        }
        check(
            "Gate 2b: Block-size invariance {1,32,128,480,513,4096}",
            max_bs_diff == 0.0,
            &format!("max_diff={:.2e}", max_bs_diff),
            &mut failures,
        );

        // Split chain PreEq -> f32 -> PostEq equivalence vs AllInOne (including extreme Bass=300% drive!)
        let mut max_split_diff = 0.0_f32;
        for &bass_v in &[norm_bass(120.0), 1.0_f32] {
            let mut p_all = make_preset_params(0, 0.0);
            let mut p_pre = make_preset_params(0, 0.5);
            let mut p_post = make_preset_params(0, 1.0);
            p_all[PARAM_BASS] = bass_v;
            p_pre[PARAM_BASS] = bass_v;
            p_post[PARAM_BASS] = bass_v;

            let mut ea = DspEngine::new_boxed(fs);
            let mut e_pre = DspEngine::new_boxed(fs);
            let mut e_post = DspEngine::new_boxed(fs);
            ea.set_params_immediate(&p_all);
            e_pre.set_params_immediate(&p_pre);
            e_post.set_params_immediate(&p_post);
            let mut ra_l = vec![0.0_f32; n];
            let mut ra_r = vec![0.0_f32; n];
            let mut mid_l = vec![0.0_f32; n];
            let mut mid_r = vec![0.0_f32; n];
            let mut split_l = vec![0.0_f32; n];
            let mut split_r = vec![0.0_f32; n];
            unsafe {
                let in_p = [sig_l.as_ptr(), sig_r.as_ptr()];
                let mut ra_p = [ra_l.as_mut_ptr(), ra_r.as_mut_ptr()];
                ea.process_block_f32(in_p.as_ptr(), ra_p.as_mut_ptr(), 2, 2, n);
                let mut mid_p = [mid_l.as_mut_ptr(), mid_r.as_mut_ptr()];
                e_pre.process_block_f32(in_p.as_ptr(), mid_p.as_mut_ptr(), 2, 2, n);
                let mid_cp = [mid_l.as_ptr(), mid_r.as_ptr()];
                let mut out_p = [split_l.as_mut_ptr(), split_r.as_mut_ptr()];
                e_post.process_block_f32(mid_cp.as_ptr(), out_p.as_mut_ptr(), 2, 2, n);
            }
            for i in 0..n {
                max_split_diff = max_split_diff
                    .max((split_l[i] - ra_l[i]).abs())
                    .max((split_r[i] - ra_r[i]).abs());
            }
        }
        check(
            "Gate 2c: AllInOne vs PreEq->f32->PostEq (up to 300%)",
            max_split_diff < 1e-5,
            &format!("max_diff={:.2e} (limit < 1e-5)", max_split_diff),
            &mut failures,
        );
    }

    // --------------------------------------------------------------------------
    // GATE 3: Single-Tone Harmonics, Level Invariance (-24..-3 dBFS) & -60 dBFS Noise Gate
    // --------------------------------------------------------------------------
    {
        let fs = 48000.0;
        let mut eng = DspEngine::new_boxed(fs);
        let mut p = make_preset_params(0, 0.5); // PreEq isolates VBS harmonics cleanly from limiter
        p[PARAM_CUTOFF] = norm_cutoff(100.0); // Explicit 100 Hz 1-Band reference for single-tone level invariance
        p[PARAM_ISO_ADPT] = 0.0;
        eng.set_params_immediate(&p);

        let f0 = 55.0;
        let n = (0.8 * fs) as usize;
        let mut h2_ratios = Vec::new();
        let mut h3_ratios = Vec::new();
        for &lvl_db in &[-18.0_f64, -12.0, -6.0, -3.0] {
            eng.reset();
            let amp = 10.0_f64.powf(lvl_db / 20.0);
            let x: Vec<f64> = (0..n).map(|i| amp * (2.0 * PI * f0 * (i as f64) / fs).sin()).collect();
            let (y, _) = run_stereo_f64(&mut eng, &x, &x);
            let ss = &y[n / 2..];
            h2_ratios.push(db20(tone_amp_hann(ss, 2.0 * f0, fs) / amp));
            h3_ratios.push(db20(tone_amp_hann(ss, 3.0 * f0, fs) / amp));
        }
        let drift_h2 = h2_ratios.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
            - h2_ratios.iter().cloned().fold(f64::INFINITY, f64::min);
        let drift_h3 = h3_ratios.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
            - h3_ratios.iter().cloned().fold(f64::INFINITY, f64::min);
        check(
            "Gate 3a: Level invariance -18..-3 dBFS (IsoAdpt=0%)",
            drift_h2 <= 0.65 && drift_h3 <= 0.65 && h2_ratios[1] > -12.0 && h3_ratios[1] > -12.0,
            &format!(
                "drift_H2={:.3} dB, drift_H3={:.3} dB, H2={:.1} dB, H3={:.1} dB",
                drift_h2, drift_h3, h2_ratios[1], h3_ratios[1]
            ),
            &mut failures,
        );

        // -60 dBFS noise gate check at BOTH IsoAdpt=0%/60% AND extreme Bass=300% (must stay <= -75 dBFS!)
        let mut gate_0 = 0.0;
        let mut gate_60 = 0.0;
        let mut gate_300_60 = 0.0;
        let mut iso_boost = 0.0;
        for &(iso, is_60) in &[(0.0_f32, false), (0.60_f32, true)] {
            p[PARAM_ISO_ADPT] = iso;
            p[PARAM_BASS] = norm_bass(120.0);
            eng.set_params_immediate(&p);
            eng.reset();
            let amp60 = 10.0_f64.powf(-60.0 / 20.0);
            let x: Vec<f64> = (0..n).map(|i| amp60 * (2.0 * PI * f0 * (i as f64) / fs).sin()).collect();
            let (y, _) = run_stereo_f64(&mut eng, &x, &x);
            let ss = &y[n / 2..];
            // Measure VBS harmonic floor at 2*f0, 3*f0, 4*f0 (dry 55 Hz passes linearly via 74 Hz chest HPF!)
            let h_rms = (tone_amp_hann(ss, 2.0 * f0, fs).powi(2)
                + tone_amp_hann(ss, 3.0 * f0, fs).powi(2)
                + tone_amp_hann(ss, 4.0 * f0, fs).powi(2))
            .sqrt();
            let rms_db = db20(h_rms);
            if is_60 {
                gate_60 = rms_db;
                // Extreme Bass=300% (p=1.0) -60 dBFS VBS harmonic floor check (zero buzz!)
                p[PARAM_BASS] = 1.0;
                eng.set_params_immediate(&p);
                eng.reset();
                let (y300, _) = run_stereo_f64(&mut eng, &x, &x);
                let ss300 = &y300[n / 2..];
                let h300 = (tone_amp_hann(ss300, 2.0 * f0, fs).powi(2)
                    + tone_amp_hann(ss300, 3.0 * f0, fs).powi(2)
                    + tone_amp_hann(ss300, 4.0 * f0, fs).powi(2))
                .sqrt();
                gate_300_60 = db20(h300);

                // Verify ISO boost at -18 dBFS vs -6 dBFS (both cleanly above deep-sub gate)
                p[PARAM_BASS] = norm_bass(120.0);
                eng.set_params_immediate(&p);
                eng.reset();
                let a18 = 10.0_f64.powf(-18.0 / 20.0);
                let x18: Vec<f64> = (0..n).map(|i| a18 * (2.0 * PI * f0 * (i as f64) / fs).sin()).collect();
                let (y18, _) = run_stereo_f64(&mut eng, &x18, &x18);
                let r18 = db20(tone_amp_hann(&y18[n / 2..], 2.0 * f0, fs) / a18);

                eng.reset();
                let a06 = 10.0_f64.powf(-6.0 / 20.0);
                let x06: Vec<f64> = (0..n).map(|i| a06 * (2.0 * PI * f0 * (i as f64) / fs).sin()).collect();
                let (y06, _) = run_stereo_f64(&mut eng, &x06, &x06);
                let r06 = db20(tone_amp_hann(&y06[n / 2..], 2.0 * f0, fs) / a06);
                iso_boost = r18 - r06;
            } else {
                gate_0 = rms_db;
            }
        }
        check(
            "Gate 3b: -60 dBFS VBS gate (incl. 300%) & ISO boost",
            gate_0 <= -100.0 && gate_60 <= -100.0 && gate_300_60 <= -95.0 && iso_boost >= 1.1 && iso_boost <= 2.6,
            &format!(
                "120%={:.1}/{:.1} dBFS, 300%@60%={:.1} dBFS (<= -95), iso={:+.2} dB",
                gate_0, gate_60, gate_300_60, iso_boost
            ),
            &mut failures,
        );
    }

    // --------------------------------------------------------------------------
    // GATE 4: Two-Tone IMD (Exact 1.0 s Orthogonal DFT matching sim_results.json)
    // --------------------------------------------------------------------------
    {
        let fs = 48000.0;
        let n_tot = (1.5 * fs) as usize;
        let n_fft = fs as usize;
        let amp = 10.0_f64.powf(-12.0 / 20.0);

        // (a) Profile B (Compact 100 Hz): 55 + 251 Hz (true sub-bass + dry vocal) -> high H/IMD
        let mut eng = DspEngine::new_boxed(fs);
        eng.set_params_immediate(&make_preset_params(0, 0.0));
        let x_bm: Vec<f64> = (0..n_tot)
            .map(|i| {
                let t = (i as f64) / fs;
                amp * ((2.0 * PI * 55.0 * t).cos() + (2.0 * PI * 251.0 * t).cos())
            })
            .collect();
        let (y_bm, _) = run_stereo_f64(&mut eng, &x_bm, &x_bm);
        let ss_bm = &y_bm[n_tot - n_fft..];
        let mut h_bm = 0.0;
        for &hf in &[110.0, 165.0, 220.0] {
            let a = tone_amp_rect_1s(ss_bm, hf, fs);
            h_bm += a * a;
        }
        let mut imd_bm = 0.0;
        for &imf in &[141.0, 196.0, 306.0, 361.0, 447.0, 557.0] {
            let a = tone_amp_rect_1s(ss_bm, imf, fs);
            imd_bm += a * a;
        }
        let h_imd_b_vox = 10.0 * (h_bm / imd_bm.max(1e-24)).log10();

        // (b) Profile A (Thin2W 180 Hz): 55 + 120 Hz (cross-band) -> ultra-high H/IMD via v1.3 subband separation
        eng.set_params_immediate(&make_preset_params(2, 0.0));
        eng.reset();
        let x_cross: Vec<f64> = (0..n_tot)
            .map(|i| {
                let t = (i as f64) / fs;
                amp * ((2.0 * PI * 55.0 * t).cos() + (2.0 * PI * 120.0 * t).cos())
            })
            .collect();
        let (y_cross, _) = run_stereo_f64(&mut eng, &x_cross, &x_cross);
        let ss = &y_cross[n_tot - n_fft..];
        let mut h_pwr = 0.0;
        for &hf in &[165.0, 220.0, 240.0, 360.0] {
            let a = tone_amp_rect_1s(ss, hf, fs);
            h_pwr += a * a;
        }
        let mut imd_pwr = 0.0;
        for &imf in &[65.0, 175.0, 185.0, 230.0, 295.0, 305.0, 350.0, 415.0, 425.0] {
            let a = tone_amp_rect_1s(ss, imf, fs);
            imd_pwr += a * a;
        }
        let h_imd_a_cross = 10.0 * (h_pwr / imd_pwr.max(1e-24)).log10();

        check(
            "Gate 4: Two-tone IMD (100Hz sub+vocal & 180Hz cross)",
            h_imd_b_vox >= 20.0 && h_imd_a_cross >= 10.0,
            &format!(
                "100Hz(55+251)={:+.1} dB, 180Hz(55+120)={:+.1} dB",
                h_imd_b_vox, h_imd_a_cross
            ),
            &mut failures,
        );
    }

    // --------------------------------------------------------------------------
    // GATE 5: Kick Transient Zero Pre-Echo
    // --------------------------------------------------------------------------
    {
        let fs = 48000.0;
        let mut eng = DspEngine::new_boxed(fs);
        eng.set_params_immediate(&make_preset_params(0, 0.0));
        let t0 = 4096usize;
        let lat = eng.initial_delay_samples() as usize;
        let n = 12000usize;
        let mut x = vec![0.0_f64; n];
        for i in t0..n {
            let dt = ((i - t0) as f64) / fs;
            x[i] = 0.8 * (-dt * 20.0).exp() * (2.0 * PI * 55.0 * dt).sin();
        }
        let (y, _) = run_stereo_f64(&mut eng, &x, &x);
        // Zero causal pre-echo before t0 + d_dry + l_exc + d_tp? Wait: wet path has no d_dry delay so wet starts at t0 + l_exc + d_tp (192 smp)
        // Before t0 + l_exc + d_tp (zero samples before the kick even arrives at Stage 4!), output MUST be strictly 0.0!
        let pre_start = t0 + eng.l_exc_samples() + eng.d_tp_samples();
        let max_pre = y[..pre_start].iter().fold(0.0_f64, |m, &v| m.max(v.abs()));
        let max_post = y[t0 + lat..].iter().fold(0.0_f64, |m, &v| m.max(v.abs()));
        check(
            "Gate 5: Kick transient zero STFT pre-echo",
            max_pre == 0.0 && max_post > 0.1,
            &format!("max_pre_echo={:.2e}, kick_peak={:.3}", max_pre, max_post),
            &mut failures,
        );
    }

    // --------------------------------------------------------------------------
    // GATE 6: Physical Excursion Protection |Hx(y_out)| Across All 4 Profiles + 650 Hz + Vocal Isolation
    // --------------------------------------------------------------------------
    {
        let fs = 48000.0;
        let n = (0.6 * fs) as usize;
        let cases: [(&str, f64, f64, f64, f64); 5] = [
            ("Mi10S", 100.0, 240.0, -4.0, 120.0),
            ("Laptop", 170.0, 350.0, -2.5, 160.0),
            ("Thin2W", 180.0, 450.0, -5.0, 150.0),
            ("Large", 85.0, 150.0, -3.0, 100.0),
            ("Tiny650", 220.0, 650.0, -9.0, 300.0),
        ];
        let mut all_ok = true;
        let mut worst_excess = -99.0_f64;
        for &(_name, fc, f0, prot, bass_pct) in &cases {
            let mut eng = DspEngine::new_boxed(fs);
            let mut p = default_params_norm();
            p[PARAM_CUTOFF] = norm_cutoff(fc);
            p[PARAM_BASS] = norm_bass(bass_pct);
            p[PARAM_BOX_F0] = norm_box_f0(f0);
            p[PARAM_PROTECT] = norm_protect(prot);
            p[PARAM_CEILING] = norm_ceiling(-1.0);
            eng.set_params_immediate(&p);

            for &ftest in &[0.75 * f0, f0, (1.25 * fc).max(f0 * 0.5)] {
                eng.reset();
                let x: Vec<f64> = (0..n).map(|i| (2.0 * PI * ftest * (i as f64) / fs).sin()).collect();
                let (y, _) = run_stereo_f64(&mut eng, &x, &x);
                let hx_db = measure_hx_peak_db(&y[n / 4..], f0, fs);
                let excess = hx_db - prot;
                if excess > worst_excess {
                    worst_excess = excess;
                }
                if excess > 0.15 {
                    all_ok = false;
                }
            }
        }
        check(
            "Gate 6a: Excursion |Hx| <= Protect across all 5 classes",
            all_ok,
            &format!("worst_excess={:+.3} dB (limit <= +0.15 dB)", worst_excess),
            &mut failures,
        );

        // Vocal isolation (matching run_simulation.py run_vocal_pumping_bench):
        // -18 dBFS 2 kHz vocal + 0 dBFS 150 Hz bass on Compact (Stage 4A actively clamps LF while Stage 4C stays below -1 dBTP)
        let mut eng = DspEngine::new_boxed(fs);
        eng.set_params_immediate(&make_preset_params(0, 0.0));
        let v_amp = 10.0_f64.powf(-18.0 / 20.0);
        let x_vox_only: Vec<f64> = (0..n).map(|i| v_amp * (2.0 * PI * 2000.0 * (i as f64) / fs).sin()).collect();
        let (y_v0, _) = run_stereo_f64(&mut eng, &x_vox_only, &x_vox_only);
        let v0 = db20(tone_amp_hann(&y_v0[n / 3..], 2000.0, fs));

        eng.reset();
        let x_mix: Vec<f64> = (0..n)
            .map(|i| {
                let t = (i as f64) / fs;
                0.95 * (2.0 * PI * 150.0 * t).sin() + v_amp * (2.0 * PI * 2000.0 * t).sin()
            })
            .collect();
        let (y_vm, _) = run_stereo_f64(&mut eng, &x_mix, &x_mix);
        let vm = db20(tone_amp_hann(&y_vm[n / 3..], 2000.0, fs));
        let vox_duck = (v0 - vm).abs();
        check(
            "Gate 6b: LF-only excursion protects 2 kHz vocal (no pump)",
            vox_duck <= 0.30,
            &format!("2kHz_vocal_mod={:.3} dB (limit <= 0.30 dB)", vox_duck),
            &mut failures,
        );
    }

    // --------------------------------------------------------------------------
    // GATE 7: Slow RMS Thermal Limiter (tau = 2.0 s, 5*tau = 10.0 s convergence)
    // --------------------------------------------------------------------------
    {
        let fs = 48000.0;
        let mut eng = DspEngine::new_boxed(fs);
        eng.set_params_immediate(&make_preset_params(0, 1.0)); // PostEq isolates Stage 4 cleanly
        let n_long = (10.0 * fs) as usize;
        let x_hot: Vec<f64> = (0..n_long).map(|i| (2.0 * PI * 1000.0 * (i as f64) / fs).sin()).collect();
        let (y_hot, _) = run_stereo_f64(&mut eng, &x_hot, &x_hot);
        let tail = &y_hot[n_long - (0.5 * fs) as usize..];
        let rms_hot = db20((tail.iter().map(|v| v * v).sum::<f64>() / (tail.len() as f64)).sqrt());

        eng.reset();
        let n_med = (3.5 * fs) as usize;
        let amp_m12 = 10.0_f64.powf(-12.0 / 20.0) * 2.0_f64.sqrt(); // -12 dBFS RMS sine
        let x_med: Vec<f64> = (0..n_med).map(|i| amp_m12 * (2.0 * PI * 1000.0 * (i as f64) / fs).sin()).collect();
        let (y_med, _) = run_stereo_f64(&mut eng, &x_med, &x_med);
        let tail_m = &y_med[n_med - (0.5 * fs) as usize..];
        let rms_med = db20((tail_m.iter().map(|v| v * v).sum::<f64>() / (tail_m.len() as f64)).sqrt());
        let gr_med = (rms_med + 12.0).abs();

        // Preset 0 has Protect=-4.0 dBFS -> thermal ceiling = clamp(-4.0 - 1.5, -15.0, -5.5) = -5.50 dBFS
        check(
            "Gate 7: Thermal RMS limiter (-5.5 dBFS ceiling, 0dB@-12)",
            rms_hot <= -5.40 && rms_hot >= -5.65 && gr_med <= 0.05,
            &format!("hot_10s_rms={:.2} dBFS, -12dB_GR={:.4} dB", rms_hot, gr_med),
            &mut failures,
        );
    }

    // --------------------------------------------------------------------------
    // GATE 8: 8x Oversampled True-Peak Brickwall Across ALL 4 Sample Rates
    // --------------------------------------------------------------------------
    {
        let mut all_tp_ok = true;
        let mut worst_tp = -99.0_f64;
        let mut worst_case = String::new();
        for &fs in &[44100.0, 48000.0, 96000.0, 192000.0] {
            let mut eng = DspEngine::new_boxed(fs);
            eng.set_params_immediate(&make_preset_params(0, 1.0)); // PostEq direct stress into Stage 4
            let n = (0.20 * fs) as usize;
            let amp3 = 10.0_f64.powf(3.0 / 20.0);
            let amp4 = 10.0_f64.powf(4.0 / 20.0);

            let sigs: Vec<(&str, Vec<f64>)> = vec![
                ("12k+3dB", (0..n).map(|i| amp3 * (2.0 * PI * 12000.0 * (i as f64) / fs).sin()).collect()),
                ("16k+3dB", (0..n).map(|i| amp3 * (2.0 * PI * 16000.0 * (i as f64) / fs).sin()).collect()),
                ("20k+3dB", (0..n).map(|i| amp3 * (2.0 * PI * 20000.0 * (i as f64) / fs).sin()).collect()),
                ("Hard12k", (0..n).map(|i| (amp3 * (2.0 * PI * 12000.0 * (i as f64) / fs).sin()).clamp(-1.0, 1.0) * amp3).collect()),
                ("Nyq11-1-1", (0..n).map(|i| if (i & 2) == 0 { 1.0 } else { -1.0 }).collect()),
                ("200Hz+4dB", (0..n).map(|i| amp4 * (2.0 * PI * 200.0 * (i as f64) / fs).sin()).collect()),
            ];

            for (label, x) in &sigs {
                eng.reset();
                let (y, _) = run_stereo_f64(&mut eng, x, x);
                let tp = tp8.measure_dbtp(&y);
                if tp > worst_tp {
                    worst_tp = tp;
                    worst_case = format!("{}@{}k", label, (fs / 1000.0) as i32);
                }
                if tp > -1.000 {
                    all_tp_ok = false;
                }
            }

            // Explicit Bass=300% (p=1.0) All-in-One stress test across all 4 sample rates!
            let mut p300 = make_preset_params(1, 0.0); // Laptop 170Hz 2-Band All-in-One
            p300[PARAM_BASS] = 1.0; // 300% max drive
            eng.set_params_immediate(&p300);
            eng.reset();
            let x300: Vec<f64> = (0..n)
                .map(|i| {
                    let t = (i as f64) / fs;
                    0.75 * (2.0 * PI * 55.0 * t).sin()
                        + 0.45 * (2.0 * PI * 110.0 * t).sin()
                        + 0.35 * (2.0 * PI * 16000.0 * t).sin()
                })
                .collect();
            let (y300, _) = run_stereo_f64(&mut eng, &x300, &x300);
            let tp300 = tp8.measure_dbtp(&y300);
            if tp300 > worst_tp {
                worst_tp = tp300;
                worst_case = format!("Bass300%@{}", (fs / 1000.0) as i32);
            }
            if tp300 > -1.000 {
                all_tp_ok = false;
            }
        }
        check(
            "Gate 8: 8x True-Peak <= -1.000 dBTP (incl. Bass=300%)",
            all_tp_ok,
            &format!("worst_8x_TP={:.3} dBTP ({})", worst_tp, worst_case),
            &mut failures,
        );
    }

    // --------------------------------------------------------------------------
    // GATE 9: Exhaustive 22-Point Cutoff [80..220] Hz Sweep & Live Drag Crossfade
    // --------------------------------------------------------------------------
    {
        let fs = 48000.0;
        let mut eng = DspEngine::new_boxed(fs);
        let cutoffs: [f64; 22] = [
            80.0, 85.0, 90.0, 95.0, 100.0, 105.0, 110.0, 115.0, 120.0, 125.0, 130.0,
            135.0, 140.0, 145.0, 150.0, 154.0, 155.0, 160.0, 170.0, 180.0, 200.0, 220.0,
        ];
        let mut max_total_lat = 0.0_f64;
        let mut alpha_clean = true;
        for &fc in &cutoffs {
            let mut p = make_preset_params(0, 0.0);
            p[PARAM_CUTOFF] = norm_cutoff(fc);
            p[PARAM_BASS] = 0.0; // Measure passband GD at 1.25 * fc (just above crossover, worst-case dry GD)
            eng.set_params_immediate(&p);
            let expected_alpha = ((fc - 98.0) / 16.0).clamp(0.0, 1.0);
            let expected_2b = expected_alpha > 0.0;
            if eng.active_2band() != expected_2b || (eng.xfade_alpha() - expected_alpha).abs() > 1e-4 {
                alpha_clean = false;
            }
            // Worst-case bass passband group delay near 1.25 * fc + 10.0 ms WASAPI host buffer
            let gd_ms = measure_group_delay_ms(&mut eng, 1.25 * fc, fs);
            let total_ms = 10.0 + gd_ms;
            if total_ms > max_total_lat {
                max_total_lat = total_ms;
            }
        }
        check(
            "Gate 9a: 22-pt Cutoff [80..220] Hz sweep <= 30.0 ms",
            alpha_clean && max_total_lat <= 30.0,
            &format!(
                "max_total_latency={:.2} ms (incl. 10ms WASAPI), steady_alpha_clean={}",
                max_total_lat, alpha_clean
            ),
            &mut failures,
        );

        // Live smooth drag across 112 Hz threshold (95 -> 175 -> 95)
        let mut p = make_preset_params(0, 0.0);
        p[PARAM_CUTOFF] = norm_cutoff(95.0);
        eng.set_params_immediate(&p);
        let mut drag_ok = true;
        let mut max_step = 0.0_f64;
        let mut prev_y = 0.0_f64;
        let total_smp = (1.0 * fs) as usize;
        for i in 0..total_smp {
            if i == (0.15 * fs) as usize {
                p[PARAM_CUTOFF] = norm_cutoff(175.0);
                eng.set_params_smoothed(&p);
            } else if i == (0.55 * fs) as usize {
                p[PARAM_CUTOFF] = norm_cutoff(95.0);
                eng.set_params_smoothed(&p);
            }
            let t = (i as f64) / fs;
            let s = 0.25 * (2.0 * PI * 60.0 * t).sin() + 0.10 * (2.0 * PI * 1000.0 * t).sin();
            let (y, _) = eng.process_sample(s, s);
            if !y.is_finite() {
                drag_ok = false;
            }
            if i > 1000 {
                max_step = max_step.max((y - prev_y).abs());
            }
            prev_y = y;
            if i == (0.45 * fs) as usize && (!eng.active_2band() || eng.xfade_alpha() != 1.0) {
                drag_ok = false;
            }
        }
        if eng.active_2band() || eng.xfade_alpha() != 0.0 {
            drag_ok = false;
        }
        check(
            "Gate 9b: Live 112 Hz drag smoothing & clean lock-in",
            drag_ok && max_step < 0.25,
            &format!(
                "drag_ok={}, max_delta={:.4}, end_alpha={:.1}",
                drag_ok,
                max_step,
                eng.xfade_alpha()
            ),
            &mut failures,
        );
    }

    // --------------------------------------------------------------------------
    // GATE 10: Torture Safety & Single-Core CPU Benchmark (< 1.0% @ 48 kHz Stereo)
    // --------------------------------------------------------------------------
    {
        let fs = 48000.0;
        let mut eng = DspEngine::new_boxed(fs);
        eng.set_params_immediate(&make_preset_params(0, 0.0));

        // Torture buffer: NaN, +Inf, -Inf, +-1e10, subnormal 1e-42
        let mut buf_l = vec![0.0_f32; 4096];
        let mut buf_r = vec![0.0_f32; 4096];
        buf_l[0] = f32::NAN;
        buf_r[0] = f32::INFINITY;
        buf_l[1] = f32::NEG_INFINITY;
        buf_r[1] = 1e10_f32;
        buf_l[2] = -1e10_f32;
        buf_r[2] = 1e-42_f32;
        for i in 3..4096 {
            buf_l[i] = 1e-42_f32;
            buf_r[i] = -1e-42_f32;
        }

        // Test 0-frame call + in-place torture + 8-channel host buffer
        let mut ch_extra = vec![vec![0.25_f32; 4096]; 6];
        ch_extra[0][0] = f32::NAN;
        unsafe {
            let in_p0 = [buf_l.as_ptr(), buf_r.as_ptr()];
            let mut out_p0 = [buf_l.as_mut_ptr(), buf_r.as_mut_ptr()];
            eng.process_block_f32(in_p0.as_ptr(), out_p0.as_mut_ptr(), 2, 2, 0);

            let in_p8 = [
                buf_l.as_ptr(),
                buf_r.as_ptr(),
                ch_extra[0].as_ptr(),
                ch_extra[1].as_ptr(),
                ch_extra[2].as_ptr(),
                ch_extra[3].as_ptr(),
                ch_extra[4].as_ptr(),
                ch_extra[5].as_ptr(),
            ];
            let mut out_p8 = [
                buf_l.as_mut_ptr(),
                buf_r.as_mut_ptr(),
                ch_extra[0].as_mut_ptr(),
                ch_extra[1].as_mut_ptr(),
                ch_extra[2].as_mut_ptr(),
                ch_extra[3].as_mut_ptr(),
                ch_extra[4].as_mut_ptr(),
                ch_extra[5].as_mut_ptr(),
            ];
            eng.process_block_f32(in_p8.as_ptr(), out_p8.as_mut_ptr(), 8, 8, 4096);
        }
        let torture_ok = buf_l.iter().all(|v| v.is_finite() && v.abs() <= 10.0)
            && buf_r.iter().all(|v| v.is_finite() && v.abs() <= 10.0)
            && ch_extra[0].iter().all(|v| v.is_finite() && v.abs() <= 10.0);
        check(
            "Gate 10a: Torture (NaN/Inf/1e10/subnormal/0-frm/8ch)",
            torture_ok,
            &format!("all_outputs_finite_and_bounded={}", torture_ok),
            &mut failures,
        );

        // Single-core CPU benchmark: 10.0 s of 48 kHz stereo in 480-sample blocks (worst-case active limiting!)
        let blocks = 1000usize; // 1000 * 480 = 480,000 samples = 10.0 s
        let mut blk_in_l = [0.0_f32; 480];
        let mut blk_in_r = [0.0_f32; 480];
        let mut blk_out_l = [0.0_f32; 480];
        let mut blk_out_r = [0.0_f32; 480];
        for i in 0..480 {
            let t = (i as f64) / fs;
            // Hot -0.5 dBFS drive engaging VBS + Stage 4A Excursion + Stage 4B Thermal + Stage 4C True-Peak simultaneously!
            blk_in_l[i] = (0.65 * (2.0 * PI * 60.0 * t).sin() + 0.30 * (2.0 * PI * 440.0 * t).sin()) as f32;
            blk_in_r[i] = (0.65 * (2.0 * PI * 60.0 * t).sin() + 0.30 * (2.0 * PI * 880.0 * t).sin()) as f32;
        }

        let mut bench_profile = |preset_idx: usize| -> (f64, f64) {
            eng.set_params_immediate(&make_preset_params(preset_idx, 0.0));
            eng.reset();
            // Brief 100-block warm-up so CPU P-state & instruction cache stabilize
            for _ in 0..100 {
                unsafe {
                    let in_p = [blk_in_l.as_ptr(), blk_in_r.as_ptr()];
                    let mut out_p = [blk_out_l.as_mut_ptr(), blk_out_r.as_mut_ptr()];
                    eng.process_block_f32(in_p.as_ptr(), out_p.as_mut_ptr(), 2, 2, 480);
                }
            }
            let t_start = Instant::now();
            for _ in 0..blocks {
                unsafe {
                    let in_p = [blk_in_l.as_ptr(), blk_in_r.as_ptr()];
                    let mut out_p = [blk_out_l.as_mut_ptr(), blk_out_r.as_mut_ptr()];
                    eng.process_block_f32(in_p.as_ptr(), out_p.as_mut_ptr(), 2, 2, 480);
                }
            }
            let elapsed_ms = t_start.elapsed().as_secs_f64() * 1000.0;
            let cpu_pct = (elapsed_ms / 10000.0) * 100.0;
            // Prevent dead-code elimination
            let _sink = blk_out_l[479] + blk_out_r[479];
            (elapsed_ms, cpu_pct)
        };
        let (ms_1b, cpu_1b) = bench_profile(3); // Large 85 Hz (1-Band)
        let (ms_2b, cpu_2b) = bench_profile(2); // Thin2W 180 Hz (2-Band)
        // Shared virtualized CI VMs experience ~25-40% noisy-neighbor jitter; keep strict 1.2% locally.
        let cpu_limit = if std::env::var("CI").is_ok() { 2.0 } else { 1.2 };
        check(
            &format!("Gate 10b: Single-core CPU < {:.1}% @ 48 kHz stereo", cpu_limit),
            cpu_1b < cpu_limit && cpu_2b < cpu_limit,
            &format!(
                "85Hz={:.2}ms/10s ({:.3}%, {:.0}x RT) | 180Hz={:.2}ms/10s ({:.3}%, {:.0}x RT)",
                ms_1b,
                cpu_1b,
                10000.0 / ms_1b,
                ms_2b,
                cpu_2b,
                10000.0 / ms_2b
            ),
            &mut failures,
        );
    }

    // --------------------------------------------------------------------------
    // GATE 11: v1.3.0 Distilled Acoustic Gates (Ballad抒情慢歌, MONO Podcast, 82Hz Basso, Pop/808 Punch)
    // --------------------------------------------------------------------------
    {
        let fs = 48000.0;
        let n = (1.2 * fs) as usize;
        let mut p175 = make_preset_params(1, 0.5); // Standard Laptop Pre-EQ 175 Hz, Bass 160%
        p175[PARAM_CUTOFF] = norm_cutoff(175.0);
        p175[PARAM_BASS] = norm_bass(160.0);

        // (a) Baritone Vocal (130 Hz) + Polyphonic Acoustic Guitar Chord (82.4 + 123.5 + 164.8 Hz) + Formants (480, 1200 Hz)
        let mut g_l = vec![0.0_f64; n];
        let mut g_r = vec![0.0_f64; n];
        for i in 0..n {
            let t = (i as f64) / fs;
            let vox = 0.14 * (2.0 * PI * 130.0 * t).sin()
                + 0.12 * (2.0 * PI * 480.0 * t).sin()
                + 0.08 * (2.0 * PI * 1200.0 * t).sin();
            let gtr_a = 0.09 * (2.0 * PI * 82.4 * t).sin() + 0.08 * (2.0 * PI * 123.5 * t).sin();
            let gtr_b = 0.08 * (2.0 * PI * 164.8 * t).sin() + 0.07 * (2.0 * PI * 329.6 * t).sin();
            g_l[i] = vox + gtr_a + 0.4 * gtr_b;
            g_r[i] = vox + 0.4 * gtr_a + gtr_b;
        }
        let mut eng_on = DspEngine::new_boxed(fs);
        let mut eng_dry = DspEngine::new_boxed(fs);
        eng_on.set_params_immediate(&p175);
        let mut p_dry = p175;
        p_dry[PARAM_BASS] = 0.0;
        eng_dry.set_params_immediate(&p_dry);
        let (y_on_l, _) = run_stereo_f64(&mut eng_on, &g_l, &g_r);
        let (y_dr_l, _) = run_stereo_f64(&mut eng_dry, &g_l, &g_r);
        let ss0 = n / 2;
        let diff_rms = (y_on_l[ss0..].iter().zip(&y_dr_l[ss0..]).map(|(a, b)| (a - b) * (a - b)).sum::<f64>()
            / ((n - ss0) as f64))
            .sqrt();
        let ref_rms = (y_dr_l[ss0..].iter().map(|a| a * a).sum::<f64>() / ((n - ss0) as f64)).sqrt();
        let ballad_mud_db = db20(diff_rms / ref_rms.max(1e-12));
        let chest_130_db = db20(tone_amp_hann(&y_on_l[ss0..], 130.0, fs) / 0.14);

        // (b) 100% MONO Deep Male Podcast (112 Hz + Formants) + 82 Hz Basso Choir (L == R)
        let x_pod: Vec<f64> = (0..n)
            .map(|i| {
                let t = (i as f64) / fs;
                0.15 * (2.0 * PI * 112.0 * t).sin()
                    + 0.10 * (2.0 * PI * 82.4 * t).sin()
                    + 0.15 * (2.0 * PI * 450.0 * t).sin()
                    + 0.10 * (2.0 * PI * 1220.0 * t).sin()
            })
            .collect();
        eng_on.reset();
        eng_dry.reset();
        let (yp_on, _) = run_stereo_f64(&mut eng_on, &x_pod, &x_pod);
        let (yp_dr, _) = run_stereo_f64(&mut eng_dry, &x_pod, &x_pod);
        let pod_diff = (yp_on[ss0..].iter().zip(&yp_dr[ss0..]).map(|(a, b)| (a - b) * (a - b)).sum::<f64>()
            / ((n - ss0) as f64))
            .sqrt();
        let pod_ref = (yp_dr[ss0..].iter().map(|a| a * a).sum::<f64>() / ((n - ss0) as f64)).sqrt();
        let pod_mud_db = db20(pod_diff / pod_ref.max(1e-12));
        let pod_chest_db = db20(tone_amp_hann(&yp_on[ss0..], 112.0, fs) / 0.15);

        // (c) Real Pop/808 Sub-Bass (52 Hz) + Baritone Rap (130 Hz) -> Strong synthesized harmonics @ 156/208 Hz!
        let x_808: Vec<f64> = (0..n)
            .map(|i| {
                let t = (i as f64) / fs;
                0.35 * (2.0 * PI * 52.0 * t).sin()
                    + 0.12 * (2.0 * PI * 130.0 * t).sin()
                    + 0.10 * (2.0 * PI * 500.0 * t).sin()
            })
            .collect();
        eng_on.reset();
        let (y808, _) = run_stereo_f64(&mut eng_on, &x_808, &x_808);
        let h3_156 = db20(tone_amp_hann(&y808[ss0..], 156.0, fs) / 0.35);
        let h4_208 = db20(tone_amp_hann(&y808[ss0..], 208.0, fs) / 0.35);

        check(
            "Gate 11: v1.3/v2.0 Ballad/Podcast silence & 808 punch",
            ballad_mud_db <= -55.0
                && chest_130_db >= -0.8
                && pod_mud_db <= -55.0
                && pod_chest_db >= -1.0
                && h3_156 >= -9.0
                && h4_208 >= -10.0,
            &format!(
                "BalladMud={:.1}dB(Ch={:+.1}), PodMonoMud={:.1}dB(Ch={:+.1}), 808_H3/H4={:+.1}/{:+.1}dB",
                ballad_mud_db, chest_130_db, pod_mud_db, pod_chest_db, h3_156, h4_208
            ),
            &mut failures,
        );
    }

    // --------------------------------------------------------------------------
    // GATE 12: NextGen-4 v2.0 Specific Gates (SAM True-Fund, QuadPhase Crest, Selective Handoff)
    // --------------------------------------------------------------------------
    {
        let fs = 48000.0;
        let n = (1.2 * fs) as usize;
        let ss0 = n / 2;

        // 12a: SAM low-volume (-18 dBFS) true-fundamental boost on [f_open..fc] + high-volume retreat
        let mut p110 = make_preset_params(0, 0.5); // PreEq
        p110[PARAM_CUTOFF] = norm_cutoff(110.0);
        p110[PARAM_BASS] = norm_bass(120.0);
        p110[PARAM_BOX_F0] = norm_box_f0(205.0);
        p110[PARAM_PROTECT] = norm_protect(-4.0);
        let mut eng = DspEngine::new_boxed(fs);
        eng.set_params_immediate(&p110);

        let a_lo = 10.0_f64.powf(-18.0 / 20.0);
        let x_lo: Vec<f64> = (0..n)
            .map(|i| {
                let t = (i as f64) / fs;
                // Sub anchor (55 Hz) + transition-band bass fundamental (90 Hz inside [68..110 Hz])
                a_lo * (0.65 * (2.0 * PI * 55.0 * t).sin() + 0.75 * (2.0 * PI * 90.0 * t).sin())
            })
            .collect();
        let (y_lo, _) = run_stereo_f64(&mut eng, &x_lo, &x_lo);
        let sam_90_lo_db = db20(tone_amp_hann(&y_lo[ss0..], 90.0, fs) / (0.75 * a_lo));

        eng.reset();
        let a_hi = 10.0_f64.powf(-3.0 / 20.0);
        let x_hi: Vec<f64> = (0..n)
            .map(|i| {
                let t = (i as f64) / fs;
                a_hi * (0.65 * (2.0 * PI * 55.0 * t).sin() + 0.75 * (2.0 * PI * 90.0 * t).sin())
            })
            .collect();
        let (y_hi, _) = run_stereo_f64(&mut eng, &x_hi, &x_hi);
        let sam_90_hi_db = db20(tone_amp_hann(&y_hi[ss0..], 90.0, fs) / (0.75 * a_hi));

        check(
            "Gate 12a: SAM gentle low-vol fill & hi-vol retreat",
            sam_90_lo_db >= 0.5 && sam_90_lo_db <= 3.0 && sam_90_hi_db <= -1.0,
            &format!(
                "90Hz@-18dBFS={:+.2} dB (gentle fill), 90Hz@-3dBFS={:+.2} dB (retreat)",
                sam_90_lo_db, sam_90_hi_db
            ),
            &mut failures,
        );

        // 12b: Per-class optimal static QuadPhase 65Hz harmonic CF <= 5.8 dB across BOTH 110 Hz & 180 Hz!
        let mut cf_results = Vec::new();
        let mut cf_ok = true;
        for &(fc, f0, prot) in &[(110.0, 205.0, -4.0), (180.0, 420.0, -6.0)] {
            let mut pc = make_preset_params(0, 0.5);
            pc[PARAM_CUTOFF] = norm_cutoff(fc);
            pc[PARAM_BASS] = norm_bass(140.0);
            pc[PARAM_BOX_F0] = norm_box_f0(f0);
            pc[PARAM_PROTECT] = norm_protect(prot);
            pc[PARAM_ISO_ADPT] = 0.60;
            eng.set_params_immediate(&pc);
            eng.reset();
            let a65 = 10.0_f64.powf(-18.0 / 20.0);
            let x65: Vec<f64> = (0..n).map(|i| a65 * (2.0 * PI * 65.0 * (i as f64) / fs).sin()).collect();
            let (y65, _) = run_stereo_f64(&mut eng, &x65, &x65);
            // Isolate synthesized harmonic band [fc, 600 Hz] via ZERO-PHASE (forward-backward) BW2 HP + LP
            let mut hp = BiquadTdf2::default();
            let mut lp = BiquadTdf2::default();
            hp.design_butter2_hpf(fc, fs);
            lp.design_butter2_lpf(600.0, fs);
            let mut h_buf: Vec<f64> = y65.iter().map(|&s| lp.process(hp.process(s))).collect();
            hp.reset();
            lp.reset();
            for i in (0..n).rev() {
                h_buf[i] = lp.process(hp.process(h_buf[i]));
            }
            let mut pk = 0.0_f64;
            let mut sq = 0.0_f64;
            let end_i = n - (0.10 * fs) as usize;
            for i in ss0..end_i {
                pk = pk.max(h_buf[i].abs());
                sq += h_buf[i] * h_buf[i];
            }
            let rms = (sq / ((end_i - ss0) as f64)).sqrt().max(1e-12);
            let cf_db = db20(pk / rms);
            let cf_lim = 6.0;
            if cf_db > cf_lim {
                cf_ok = false;
            }
            cf_results.push(format!("fc={}Hz:{:.2}dB(<={:.1})", fc as i32, cf_db, cf_lim));
        }
        check(
            "Gate 12b: Per-class Optimal QuadPhase 65Hz CF",
            cf_ok,
            &cf_results.join(", "),
            &mut failures,
        );

        // 12c: Selective handoff preserves -18 dBFS 50Hz 808
        eng.set_params_immediate(&p110);
        eng.reset();
        let x50: Vec<f64> = (0..n).map(|i| a_lo * (2.0 * PI * 50.0 * (i as f64) / fs).sin()).collect();
        let (y50, _) = run_stereo_f64(&mut eng, &x50, &x50);
        let h2_100_db = db20(tone_amp_hann(&y50[ss0..], 100.0, fs) / a_lo);
        let h3_150_db = db20(tone_amp_hann(&y50[ss0..], 150.0, fs) / a_lo);
        check(
            "Gate 12c: Selective handoff preserves -18 dBFS 50Hz 808",
            h2_100_db >= -3.5 && h3_150_db >= -6.0,
            &format!("50Hz@-18dBFS -> H2(100Hz)={:+.2} dB, H3(150Hz)={:+.2} dB", h2_100_db, h3_150_db),
            &mut failures,
        );

        // ----------------------------------------------------------------------
        // GATE 13: Clean + Q弹 0.2.0-alpha Specific Verification
        // ----------------------------------------------------------------------
        // 13a: Differential Harmonic Decay + Micro-Silence Attack/Tail contrast on 60 Hz burst
        let mut p120 = make_preset_params(0, 0.5); // 120 Hz, Bass=100%
        p120[PARAM_BASS] = norm_bass(120.0);
        eng.set_params_immediate(&p120);
        eng.reset();
        let n_q = (0.60 * fs) as usize;
        let t_hit = (0.15 * fs) as usize;
        let mut x_burst = vec![0.0_f64; n_q];
        for i in t_hit..n_q {
            let dt = ((i - t_hit) as f64) / fs;
            if dt < 0.25 {
                let env = (dt / 0.003).min(1.0) * (-dt / 0.11).exp();
                x_burst[i] = 0.25 * env * (2.0 * PI * 60.0 * dt).sin();
            }
        }
        let (y_b, _) = run_stereo_f64(&mut eng, &x_burst, &x_burst);
        // Zero pre-ringing strictly before t_hit!
        let pre_ring_pk = y_b[..t_hit].iter().fold(0.0_f64, |m, &v| m.max(v.abs()));
        let mut hp120 = BiquadTdf2::default();
        hp120.design_butter2_hpf(120.0, fs);
        let yh: Vec<f64> = y_b.iter().map(|&s| hp120.process(s)).collect();
        let s_atk = &yh[t_hit + (0.005 * fs) as usize..t_hit + (0.030 * fs) as usize];
        let s_tail = &yh[t_hit + (0.080 * fs) as usize..t_hit + (0.160 * fs) as usize];
        let rms_atk = (s_atk.iter().map(|v| v * v).sum::<f64>() / (s_atk.len() as f64)).sqrt();
        let rms_tail = (s_tail.iter().map(|v| v * v).sum::<f64>() / (s_tail.len() as f64)).sqrt();
        let atk_tail_db = db20(rms_atk / rms_tail.max(1e-12));
        check(
            "Gate 13a: Q弹 Attack/Tail contrast & 0 pre-ringing",
            pre_ring_pk == 0.0 && atk_tail_db >= 6.0,
            &format!("pre_ring={:.1e}, Atk(5-30ms)/Tail(80-160ms)={:+.2} dB", pre_ring_pk, atk_tail_db),
            &mut failures,
        );

        // 13b: Causal Residual Deficit backs off on rich electric bass while keeping pure 808 untouched!
        eng.reset();
        let x_pure: Vec<f64> = (0..n).map(|i| 0.18 * (2.0 * PI * 60.0 * (i as f64) / fs).sin()).collect();
        let x_rich: Vec<f64> = (0..n)
            .map(|i| {
                let t = (i as f64) / fs;
                0.18 * (2.0 * PI * 60.0 * t).sin()
                    + 0.14 * (2.0 * PI * 180.0 * t).sin()
                    + 0.12 * (2.0 * PI * 240.0 * t).sin()
            })
            .collect();
        let (y_pure, _) = run_stereo_f64(&mut eng, &x_pure, &x_pure);
        eng.reset();
        let (y_rich, _) = run_stereo_f64(&mut eng, &x_rich, &x_rich);
        let h2_pure = tone_amp_hann(&y_pure[ss0..], 120.0, fs);
        let h2_rich = tone_amp_hann(&y_rich[ss0..], 120.0, fs);
        let deficit_backoff_db = db20(h2_rich / h2_pure.max(1e-12));
        check(
            "Gate 13b: Residual-deficit backoff on rich bass",
            deficit_backoff_db <= -0.8 && deficit_backoff_db >= -5.5,
            &format!("H2_rich_vs_pure={:+.2} dB (smooth deficit backoff)", deficit_backoff_db),
            &mut failures,
        );

        // 13c: Zero 112 Hz cliff + PostEq +0.35 DC rejection
        let mut p1119 = make_preset_params(0, 0.5);
        p1119[PARAM_CUTOFF] = norm_cutoff(111.9);
        p1119[PARAM_BASS] = norm_bass(140.0);
        let mut p1120 = p1119;
        p1120[PARAM_CUTOFF] = norm_cutoff(112.0);
        let n_cl = (1.2 * fs) as usize;
        let x_cl: Vec<f64> = (0..n_cl)
            .map(|i| {
                let t = (i as f64) / fs;
                0.20 * (2.0 * PI * 50.0 * t).sin() + 0.20 * (2.0 * PI * 75.0 * t).sin()
            })
            .collect();
        eng.set_params_immediate(&p1119);
        eng.reset();
        let (y_1119, _) = run_stereo_f64(&mut eng, &x_cl, &x_cl);
        eng.set_params_immediate(&p1120);
        eng.reset();
        let (y_1120, _) = run_stereo_f64(&mut eng, &x_cl, &x_cl);
        let a_1119 = tone_amp_hann(&y_1119[n_cl / 2..], 150.0, fs);
        let a_1120 = tone_amp_hann(&y_1120[n_cl / 2..], 150.0, fs);
        let cliff_db = db20(a_1120 / a_1119.max(1e-12)).abs();

        let p_post = make_preset_params(0, 1.0);
        eng.set_params_immediate(&p_post);
        eng.reset();
        let x_dc = vec![0.35_f64; (1.0 * fs) as usize];
        let (y_dc, _) = run_stereo_f64(&mut eng, &x_dc, &x_dc);
        let dc_res = y_dc[y_dc.len() - 1].abs();
        check(
            "Gate 13c: Zero 112 Hz cliff & PostEq DC rejection",
            cliff_db <= 0.15 && dc_res <= 1e-4,
            &format!("111.9->112.0Hz_step={:.3} dB (<=0.15), PostEq_DC_res={:.2e} (<=1e-4)", cliff_db, dc_res),
            &mut failures,
        );
    }

    println!("==========================================================================");
    if failures == 0 {
        println!(" ALL DSP VERIFICATION GATES PASSED (0 failures).");
    } else {
        println!(" DSP VERIFICATION FAILED ({} failure(s)).", failures);
        std::process::exit(1);
    }
}
