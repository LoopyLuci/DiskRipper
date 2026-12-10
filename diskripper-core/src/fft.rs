//! Iterative radix-2 Cooley-Tukey FFT used by the ML feature pipelines.
//!
//! The earlier implementations used a naive O(n^2) DFT for every window,
//! which made fingerprinting a 2-second clip take tens of seconds and made
//! chroma extraction scale quadratically with track length. This is an
//! in-place, non-recursive O(n log n) FFT for power-of-two lengths, with
//! zero-padding to the next power of two for anything else.

/// Real FFT magnitude spectrum of `signal`, in the same layout as the old
/// DFT: unnormalized magnitudes `|X[k]|` for k in 0..n/2.
///
/// Input is zero-padded to the next power of two when necessary. For
/// power-of-two inputs the result is the exact DFT (up to floating point).
pub fn fft_magnitudes(signal: &[f64]) -> Vec<f64> {
    let n = signal.len();
    if n == 0 {
        return Vec::new();
    }

    let fft_len = n.next_power_of_two();
    let mut re = vec![0.0f64; fft_len];
    let mut im = vec![0.0f64; fft_len];
    re[..n].copy_from_slice(signal);

    fft_in_place(&mut re, &mut im);

    // Keep the original bin count: for power-of-two input this is n/2,
    // for padded input we truncate the padded spectrum to n/2 bins.
    re[..n / 2]
        .iter()
        .enumerate()
        .map(|(k, &r)| {
            let i = im[k];
            (r * r + i * i).sqrt()
        })
        .collect()
}

/// In-place iterative radix-2 Cooley-Tukey FFT.
///
/// `re` and `im` must have equal, power-of-two length (or be empty).
pub fn fft_in_place(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    debug_assert_eq!(n, im.len());
    if n <= 1 {
        return;
    }

    // Bit-reversal permutation.
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    // Butterflies.
    let mut len = 2usize;
    while len <= n {
        let angle = -2.0 * std::f64::consts::PI / len as f64;
        let wlen_re = angle.cos();
        let wlen_im = angle.sin();
        let half = len / 2;

        let mut start = 0;
        while start < n {
            let mut w_re = 1.0f64;
            let mut w_im = 0.0f64;
            for k in 0..half {
                let a = start + k;
                let b = a + half;
                let v_re = re[b] * w_re - im[b] * w_im;
                let v_im = re[b] * w_im + im[b] * w_re;
                re[b] = re[a] - v_re;
                im[b] = im[a] - v_im;
                re[a] += v_re;
                im[a] += v_im;

                let next_re = w_re * wlen_re - w_im * wlen_im;
                w_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_re;
            }
            start += len;
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Naive O(n^2) DFT reference implementation.
    fn naive_dft_magnitudes(signal: &[f64]) -> Vec<f64> {
        let n = signal.len();
        (0..n / 2)
            .map(|k| {
                let mut re = 0.0;
                let mut im = 0.0;
                for (t, &sample) in signal.iter().enumerate() {
                    let angle = -2.0 * std::f64::consts::PI * k as f64 * t as f64 / n as f64;
                    re += sample * angle.cos();
                    im += sample * angle.sin();
                }
                (re * re + im * im).sqrt()
            })
            .collect()
    }

    #[test]
    fn fft_matches_naive_dft_for_power_of_two() {
        let signal: Vec<f64> = (0..64)
            .map(|i| {
                let t = i as f64;
                (t * 0.7).sin() * 0.5 + (t * 3.0).cos() * 0.25 + 0.1 * (t * 11.0).sin()
            })
            .collect();

        let fast = fft_magnitudes(&signal);
        let reference = naive_dft_magnitudes(&signal);

        assert_eq!(fast.len(), reference.len());
        for (i, (got, want)) in fast.iter().zip(reference.iter()).enumerate() {
            let diff = (got - want).abs();
            assert!(
                diff < 1e-9 * want.max(1.0),
                "bin {i}: fft={got} naive={want} diff={diff}"
            );
        }
    }

    #[test]
    fn fft_matches_naive_dft_for_impulse() {
        let signal = vec![0.0f64, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let fast = fft_magnitudes(&signal);
        // A unit impulse has a flat magnitude spectrum.
        for (i, &m) in fast.iter().enumerate() {
            assert!((m - 1.0).abs() < 1e-9, "bin {i}: {}", m);
        }
    }

    #[test]
    fn fft_zero_input_is_zero() {
        let signal = vec![0.0f64; 128];
        let magnitudes = fft_magnitudes(&signal);
        assert!(magnitudes.iter().all(|&m| m == 0.0));
    }

    #[test]
    fn fft_handles_non_power_of_two_by_padding() {
        let signal: Vec<f64> = (0..100).map(|i| (i as f64).sin()).collect();
        let magnitudes = fft_magnitudes(&signal);
        assert_eq!(magnitudes.len(), 50);
        assert!(magnitudes.iter().all(|m| m.is_finite()));
    }

    #[test]
    fn fft_empty_input() {
        assert!(fft_magnitudes(&[]).is_empty());
    }
}
