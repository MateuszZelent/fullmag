//! API side of the live observation demand (see `accepted_live_demand`).
//!
//! The demand is the union of
//! - the quantities the Control Room displays (`observation_quantities`,
//!   derived from the visualization state on every display mutation), and
//! - the spatial quantities any client read through the field endpoints in the
//!   last `RECENT_FIELD_REQUEST_WINDOW` (Inspector panels, Python clients).
//!
//! The projector publishes it beside the active run whenever it changes.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use fullmag_quantities::{normalize_quantity_id, quantity_spec};
use fullmag_runner::quantities::QuantityKind;

const RECENT_FIELD_REQUEST_WINDOW: Duration = Duration::from_secs(15);
const MAX_RECENT_FIELD_REQUESTS: usize = 32;

fn canonical_spatial_quantity(quantity_id: &str) -> Option<String> {
    let quantity = normalize_quantity_id(quantity_id.trim()).ok()?;
    let spec = quantity_spec(quantity.as_str())?;
    let supported_shape = matches!(
        spec.shape,
        QuantityKind::VectorField | QuantityKind::SpatialScalar
    ) || (quantity.as_str() == "spin_current_tensor"
        && spec.shape == QuantityKind::TensorField
        && spec.n_comp == 9);
    supported_shape.then(|| quantity.as_str().to_owned())
}

/// Record that a client read a spatial field in this session, so live capture keeps it.
pub(crate) fn note_live_field_request(state: &crate::AppState, quantity_id: &str) {
    note_live_field_request_in(&state.recent_field_requests, quantity_id);
}

fn note_live_field_request_in(
    recent_requests: &Mutex<BTreeMap<String, Instant>>,
    quantity_id: &str,
) {
    let Some(quantity) = canonical_spatial_quantity(quantity_id) else {
        return;
    };
    let Ok(mut recent) = recent_requests.lock() else {
        return;
    };
    let now = Instant::now();
    recent.retain(|_, at| now.duration_since(*at) <= RECENT_FIELD_REQUEST_WINDOW);
    if recent.len() >= MAX_RECENT_FIELD_REQUESTS && !recent.contains_key(&quantity) {
        return;
    }
    recent.insert(quantity, now);
}

/// Displayed quantities first, then recently read ones; canonical, deduplicated.
/// An empty demand clears earlier requests and leaves only live magnetization.
fn current_live_demand(
    display: &[String],
    recent_requests: &Mutex<BTreeMap<String, Instant>>,
) -> Vec<String> {
    let mut demand: Vec<String> = Vec::new();
    let mut push = |quantity: String| {
        if !demand.contains(&quantity) {
            demand.push(quantity);
        }
    };
    for quantity in display.iter().filter_map(|id| canonical_spatial_quantity(id)) {
        push(quantity);
    }
    if let Ok(recent) = recent_requests.lock() {
        let now = Instant::now();
        for (quantity, at) in recent.iter() {
            if now.duration_since(*at) <= RECENT_FIELD_REQUEST_WINDOW {
                push(quantity.clone());
            }
        }
    }
    demand
}

fn display_quantities(display: &crate::CurrentDisplaySelection) -> &[String] {
    if display.observation_quantities.is_empty() {
        // Older saved display settings only pin the global selection.
        std::slice::from_ref(&display.selection.quantity)
    } else {
        &display.observation_quantities
    }
}

/// Publish the current demand for `run_id` when it differs from the last one
/// published. Failures are logged; the worker then keeps its previous demand.
pub(crate) async fn publish_live_demand(
    state: &crate::AppState,
    store_root: &Path,
    run_id: &str,
    last_published: &mut Option<(String, Vec<String>)>,
) {
    let display = {
        let display = state.current_display_selection.read().await;
        display_quantities(&display).to_vec()
    };
    let demand = current_live_demand(&display, &state.recent_field_requests);
    if last_published
        .as_ref()
        .is_some_and(|(published_run, published)| published_run == run_id && *published == demand)
    {
        return;
    }
    let root = store_root.to_path_buf();
    let run = run_id.to_owned();
    let quantities = demand.clone();
    let written = tokio::task::spawn_blocking(move || {
        crate::accepted_live_demand::write_accepted_live_demand(&root, &run, &quantities)
    })
    .await;
    match written {
        Ok(Ok(true)) => *last_published = Some((run_id.to_owned(), demand)),
        Ok(Ok(false)) => {}
        Ok(Err(error)) => tracing::warn!(error = %error, "accepted live demand not published"),
        Err(error) => tracing::warn!(error = %error, "accepted live demand task failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_display_demand_keeps_recent_api_requests_until_they_expire() {
        let recent = Mutex::new(BTreeMap::new());
        assert!(current_live_demand(&[], &recent).is_empty());
        note_live_field_request_in(&recent, "H_demag");
        assert_eq!(current_live_demand(&[], &recent), ["H_demag".to_string()]);
        *recent.lock().unwrap().get_mut("H_demag").unwrap() =
            Instant::now() - RECENT_FIELD_REQUEST_WINDOW - Duration::from_secs(1);
        assert!(current_live_demand(&[], &recent).is_empty());

        let mut legacy_display = crate::CurrentDisplaySelection::default();
        legacy_display.selection.quantity = "H_eff".to_string();
        assert_eq!(
            current_live_demand(display_quantities(&legacy_display), &recent),
            ["H_eff".to_string()]
        );
    }

    #[test]
    fn display_demand_is_canonical_and_spatial_only() {
        let recent = Mutex::new(BTreeMap::new());
        let demand = current_live_demand(
            &[
                "m".to_string(),
                "E_total".to_string(),
                "spin_current_tensor".to_string(),
            ],
            &recent,
        );
        assert!(demand.contains(&"m".to_string()));
        assert!(demand.contains(&"spin_current_tensor".to_string()));
        assert!(!demand.contains(&"E_total".to_string()));
    }
}
