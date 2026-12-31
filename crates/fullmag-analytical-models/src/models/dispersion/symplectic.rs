//! Exact pure-Rust symplectic eigensolvers for linearized LLG dynamic matrices.
//!
//! Solves positive eigenfrequencies and Verba–Körber precession ellipticities of:
//! - Real symmetric positive-definite `2N × 2N` matrix `H` under `J_2 = [[0, I_N], [I_N, 0]]`,
//!   arising from `(u_1, i u_2)` representations (in-plane Kalinikos–Slavin matrix and Gallardo SAF).
//! - Hermitian positive-definite `2N × 2N` matrix `H = H_R + i H_I` under Fullmag's canonical
//!   symplectic matrix `Σ = [[0, +i I_N], [-i I_N, 0]]` (`exp(+i ω t - i k·r)` convention),
//!   arising from oblique-field Kalinikos–Slavin multi-mode hybridization and general SAF bilayers.

use nalgebra::DMatrix;

/// Positive eigenfrequency [Hz] and exact Verba–Körber precession ellipticity `ε >= 1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SymplecticEigenpair {
    pub freq_hz: f64,
    pub ellipticity: f64,
}

fn cholesky_lower_real(h: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
    let dim = h.len();
    let mut l = vec![vec![0.0_f64; dim]; dim];
    for i in 0..dim {
        for j in 0..=i {
            let mut s = h[i][j];
            for k in 0..j {
                s -= l[i][k] * l[j][k];
            }
            if i == j {
                if !s.is_finite() || s <= 1e-18 {
                    return None;
                }
                l[i][j] = s.sqrt();
            } else {
                l[i][j] = s / l[j][j];
            }
        }
    }
    Some(l)
}

fn cholesky_lower_hermitian(
    hr: &[Vec<f64>],
    hi: &[Vec<f64>],
) -> Option<(Vec<Vec<f64>>, Vec<Vec<f64>>)> {
    let dim = hr.len();
    let mut lr = vec![vec![0.0_f64; dim]; dim];
    let mut li = vec![vec![0.0_f64; dim]; dim];
    for i in 0..dim {
        for j in 0..=i {
            let mut sr = hr[i][j];
            let mut si = hi[i][j];
            for k in 0..j {
                let lik_r = lr[i][k];
                let lik_i = li[i][k];
                let ljk_r = lr[j][k];
                let ljk_i = li[j][k];
                sr -= lik_r * ljk_r + lik_i * ljk_i;
                si -= lik_i * ljk_r - lik_r * ljk_i;
            }
            if i == j {
                if !sr.is_finite() || sr <= 1e-18 {
                    return None;
                }
                lr[i][j] = sr.sqrt();
                li[i][j] = 0.0;
            } else {
                let diag = lr[j][j];
                lr[i][j] = sr / diag;
                li[i][j] = si / diag;
            }
        }
    }
    Some((lr, li))
}

/// Solves positive eigenfrequencies and exact ellipticities of `ω u = J_2 H u`,
/// where `H` is `2N × 2N` real symmetric positive-definite and `J_2 = [[0, I_N], [I_N, 0]]`.
///
/// Uses `H = L L^T`, transforms to the real symmetric matrix `W = L^T J_2 L`, and diagonalizes
/// `W` via `nalgebra::SymmetricEigen`.
pub fn solve_symplectic_real(h: &[Vec<f64>], n: usize) -> Option<Vec<SymplecticEigenpair>> {
    let dim = 2 * n;
    if h.len() != dim {
        return None;
    }
    let l = cholesky_lower_real(h)?;

    let mut w = DMatrix::<f64>::zeros(dim, dim);
    for i in 0..dim {
        for j in i..dim {
            let mut s = 0.0;
            for r in 0..n {
                s += l[r][i] * l[n + r][j] + l[n + r][i] * l[r][j];
            }
            w[(i, j)] = s;
            w[(j, i)] = s;
        }
    }

    let eig = w.symmetric_eigen();
    let mut pairs: Vec<SymplecticEigenpair> = Vec::with_capacity(n);
    for col in 0..dim {
        let freq_hz = eig.eigenvalues[col];
        if !freq_hz.is_finite() || freq_hz <= 0.0 {
            continue;
        }
        // Back-solve L^T u = v
        let mut u = vec![0.0_f64; dim];
        for i in (0..dim).rev() {
            let mut s = eig.eigenvectors[(i, col)];
            for j in (i + 1)..dim {
                s -= l[j][i] * u[j];
            }
            u[i] = s / l[i][i];
        }
        let mut norm2 = 0.0;
        let mut symp = 0.0;
        for r in 0..n {
            let a = u[r];
            let b = u[n + r];
            norm2 += a * a + b * b;
            symp += 2.0 * a * b;
        }
        let ellipticity = if symp.abs() > 1e-18 {
            (norm2 / symp.abs()).max(1.0)
        } else {
            1.0
        };
        pairs.push(SymplecticEigenpair {
            freq_hz,
            ellipticity,
        });
    }
    pairs.sort_by(|a, b| a.freq_hz.total_cmp(&b.freq_hz));
    if pairs.len() < n {
        return None;
    }
    // Keep the N positive eigenvalues (in case numerical noise left extra tiny values).
    if pairs.len() > n {
        pairs.drain(0..(pairs.len() - n));
    }
    Some(pairs)
}

/// Solves positive eigenfrequencies and exact Verba–Körber ellipticities of `ω u = Σ H u`,
/// where `H = H_R + i H_I` is `2N × 2N` Hermitian positive-definite and
/// `Σ = [[0, +i I_N], [-i I_N, 0]]` (Fullmag `exp(+i ω t - i k·r)` convention).
///
/// Uses Hermitian Cholesky `H = L L^H`, forms Hermitian `W = L^H Σ L`, and diagonalizes
/// its `4N × 4N` real symmetric embedding `[[W_R, -W_I], [W_I, W_R]]`.
pub fn solve_symplectic_hermitian(
    hr: &[Vec<f64>],
    hi: &[Vec<f64>],
    n: usize,
) -> Option<Vec<SymplecticEigenpair>> {
    let dim = 2 * n;
    if hr.len() != dim || hi.len() != dim {
        return None;
    }
    let (lr, li) = cholesky_lower_hermitian(hr, hi)?;

    // SL = Σ * L where Σ = [[0, +i I_N], [-i I_N, 0]]:
    //   row r < N:     +i * L[N+r] = (-LI[N+r], +LR[N+r])
    //   row N+r >= N:  -i * L[r]   = (+LI[r],   -LR[r])
    let mut slr = vec![vec![0.0_f64; dim]; dim];
    let mut sli = vec![vec![0.0_f64; dim]; dim];
    for r in 0..n {
        for j in 0..dim {
            slr[r][j] = -li[n + r][j];
            sli[r][j] = lr[n + r][j];
            slr[n + r][j] = li[r][j];
            sli[n + r][j] = -lr[r][j];
        }
    }

    // W = L^H * SL is dim × dim Hermitian
    let mut wr = vec![vec![0.0_f64; dim]; dim];
    let mut wi = vec![vec![0.0_f64; dim]; dim];
    for a in 0..dim {
        for b in a..dim {
            let mut sr = 0.0;
            let mut si = 0.0;
            for r in 0..dim {
                let lar = lr[r][a];
                let lai = li[r][a];
                let sbr = slr[r][b];
                let sbi = sli[r][b];
                sr += lar * sbr + lai * sbi;
                si += lar * sbi - lai * sbr;
            }
            wr[a][b] = sr;
            wr[b][a] = sr;
            wi[a][b] = si;
            wi[b][a] = -si;
        }
    }

    let embed_dim = 2 * dim;
    let mut w_embed = DMatrix::<f64>::zeros(embed_dim, embed_dim);
    for i in 0..dim {
        for j in 0..dim {
            w_embed[(i, j)] = wr[i][j];
            w_embed[(i, dim + j)] = -wi[i][j];
            w_embed[(dim + i, j)] = wi[i][j];
            w_embed[(dim + i, dim + j)] = wr[i][j];
        }
    }

    let eig = w_embed.symmetric_eigen();
    let mut pos_cols: Vec<(f64, usize)> = (0..embed_dim)
        .filter_map(|c| {
            let v = eig.eigenvalues[c];
            if v.is_finite() && v > 0.0 {
                Some((v, c))
            } else {
                None
            }
        })
        .collect();
    pos_cols.sort_by(|a, b| a.0.total_cmp(&b.0));
    if pos_cols.len() < 2 * n {
        return None;
    }
    // Every complex eigenpair appears twice in the real embedding; pick each pair's representative.
    let start = pos_cols.len() - 2 * n;
    let mut out = Vec::with_capacity(n);
    for m in 0..n {
        let (freq_hz, col) = pos_cols[start + 2 * m];
        let mut ur = vec![0.0_f64; dim];
        let mut ui = vec![0.0_f64; dim];
        for i in (0..dim).rev() {
            let mut sr = eig.eigenvectors[(i, col)];
            let mut si = eig.eigenvectors[(dim + i, col)];
            for j in (i + 1)..dim {
                let l_r = lr[j][i];
                let l_i = li[j][i];
                let ujr = ur[j];
                let uji = ui[j];
                sr -= l_r * ujr + l_i * uji;
                si -= l_r * uji - l_i * ujr;
            }
            let diag = lr[i][i];
            ur[i] = sr / diag;
            ui[i] = si / diag;
        }
        let mut norm2 = 0.0;
        let mut symp = 0.0;
        for r in 0..n {
            let tr = ur[r];
            let ti = ui[r];
            let pr = ur[n + r];
            let pi = ui[n + r];
            norm2 += tr * tr + ti * ti + pr * pr + pi * pi;
            // u^H Σ u = i * sum_r (u1*_r u2_r - u2*_r u1_r) = -2 * sum_r Im(u1*_r u2_r)
            symp += 2.0 * (tr * pi - ti * pr);
        }
        let ellipticity = if symp.abs() > 1e-18 {
            (norm2 / symp.abs()).max(1.0)
        } else {
            1.0
        };
        out.push(SymplecticEigenpair {
            freq_hz,
            ellipticity,
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_and_hermitian_symplectic_solvers_match_exact_single_mode_kittel() {
        let f1 = 4.0e9;
        let f2 = 16.0e9;
        let h_real = vec![vec![f1, 0.0], vec![0.0, f2]];
        let p_real = solve_symplectic_real(&h_real, 1).expect("real symplectic");
        assert_eq!(p_real.len(), 1);
        assert!((p_real[0].freq_hz - 8.0e9).abs() < 1e-5);
        assert!((p_real[0].ellipticity - (f1 + f2) / (2.0 * 8.0e9)).abs() < 1e-12);

        let hi = vec![vec![0.0, 0.0], vec![0.0, 0.0]];
        let p_herm = solve_symplectic_hermitian(&h_real, &hi, 1).expect("hermitian symplectic");
        assert_eq!(p_herm.len(), 1);
        assert!((p_herm[0].freq_hz - 8.0e9).abs() < 1e-5);
        assert!((p_herm[0].ellipticity - p_real[0].ellipticity).abs() < 1e-12);
    }

    #[test]
    fn real_and_hermitian_symplectic_solvers_preserve_identical_nonreciprocity_sign() {
        // Test 2x2 coupled system where H_{1,2} = i * C with symmetric C = [[0, g], [g, 0]]
        // Under (u1, i u2) real representation: H_real = [[A, -C], [-C^T, B]] -> matches Σ = [[0, +i], [-i, 0]]
        let a = 12.0e9;
        let b = 8.0e9;
        let j = 2.0e9;
        let g = 1.5e9;
        // Real (u1, i u2): C_cross = [[0, +g], [+g, 0]] -> in Hermitian (u1, u2), H_{0,3} = +i*g, H_{1,2} = +i*g
        // Check: J_2 H_real = [[C_cross^T, B], [A, C_cross]] vs Σ H_herm = [[+i*(-i C^T), +i B], [-i A, -i*(i C)]] = [[+C^T, +i B], [-i A, +C]]
        // Identical characteristic polynomial!
        let h_real = vec![
            vec![a, j, 0.0, g],
            vec![j, a, g, 0.0],
            vec![0.0, g, b, j],
            vec![g, 0.0, j, b],
        ];
        let hr = vec![
            vec![a, j, 0.0, 0.0],
            vec![j, a, 0.0, 0.0],
            vec![0.0, 0.0, b, j],
            vec![0.0, 0.0, j, b],
        ];
        let hi = vec![
            vec![0.0, 0.0, 0.0, g],
            vec![0.0, 0.0, g, 0.0],
            vec![0.0, -g, 0.0, 0.0],
            vec![-g, 0.0, 0.0, 0.0],
        ];
        let p_real = solve_symplectic_real(&h_real, 2).expect("real 4x4");
        let p_herm = solve_symplectic_hermitian(&hr, &hi, 2).expect("herm 4x4");
        assert_eq!(p_real.len(), 2);
        assert_eq!(p_herm.len(), 2);
        for m in 0..2 {
            assert!(
                (p_real[m].freq_hz - p_herm[m].freq_hz).abs() < 1e-3,
                "mode {m}: real={} vs herm={}",
                p_real[m].freq_hz,
                p_herm[m].freq_hz
            );
            assert!((p_real[m].ellipticity - p_herm[m].ellipticity).abs() < 1e-9);
        }
    }
}
