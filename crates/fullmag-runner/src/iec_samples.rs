//! Flatten once at configuration time. A mapped stack uses the v2 ABI for all
//! IEC terms, so a scalar neighbour contributes a broadcast, never a missing row.
use crate::RunError;
use fullmag_ir::{IecSampleIR, ResolvedIecSpacerIR};

pub(crate) struct LocalTerms {
    pub j1: Vec<f64>,
    pub j2: Vec<f64>,
}

pub(crate) fn pack<'a>(
    quadrature: usize,
    terms: impl Iterator<
            Item = (
                usize,
                f64,
                f64,
                &'a [IecSampleIR],
                Option<&'a ResolvedIecSpacerIR>,
            ),
        > + Clone,
) -> Result<Option<LocalTerms>, RunError> {
    let mut count = 0;
    for (pairs, _, _, samples, spacer) in terms.clone() {
        fullmag_ir::validate_iec_samples(samples, spacer, pairs, quadrature)
            .map_err(|message| RunError { message })?;
        count += samples.len();
    }
    if count == 0 {
        return Ok(None);
    }
    let mut j1 = Vec::with_capacity(count);
    let mut j2 = Vec::with_capacity(count);
    for (pairs, a, b, samples, _) in terms {
        if samples.is_empty() {
            j1.resize(j1.len() + pairs * quadrature, a);
            j2.resize(j2.len() + pairs * quadrature, b);
        } else {
            j1.extend(samples.iter().map(|s| s.j1_j_per_m2));
            j2.extend(samples.iter().map(|s| s.j2_j_per_m2));
        }
    }
    Ok(Some(LocalTerms { j1, j2 }))
}
