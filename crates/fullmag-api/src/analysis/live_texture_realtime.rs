//! Event-driven invalidation for the session's live texture collection.

use std::sync::Arc;
use std::time::Duration;

use crate::schemas::realtime::{RealtimeResourceChange, RealtimeResourceName};
use crate::types::AppState;

pub(crate) fn texture_change(revision: u64) -> RealtimeResourceChange {
    RealtimeResourceChange {
        resource: RealtimeResourceName::LiveTextures,
        revision,
        resource_id: Some("collection".to_string()),
        quantity_ids: Vec::new(),
        broad: false,
        domain_generation_id: None,
        recommended_fetch: Some("/v2/sessions/current/analysis/textures".to_string()),
    }
}

/// One listener per live session context. The watch retains the latest revision
/// while the listener is throttled and while no websocket is connected.
pub(crate) fn start(state: Arc<AppState>) {
    if !state.live_textures.claim_realtime_listener() {
        return;
    }
    let mut revisions = state.live_textures.subscribe_revisions();
    let mut closed = state.closed_tx.subscribe();
    tokio::spawn(async move {
        loop {
            if *closed.borrow() {
                break;
            }
            // Mark this revision seen before publishing. Any later update remains
            // pending in the watch and is sent after the throttle window.
            let revision = *revisions.borrow_and_update();
            {
                // Capture identity and publish under the same transition guard.
                let _transition = state.current_live_session_transition.lock().await;
                let identity = state
                    .current_live_state
                    .read()
                    .await
                    .as_ref()
                    .map(|snapshot| {
                        (
                            snapshot.session.session_id.clone(),
                            snapshot.run.as_ref().map(|run| run.run_id.clone()),
                        )
                    });
                if let Some((session_id, run_id)) = identity {
                    if let Err(error) = crate::publish_current_live_realtime_resource_changes(
                        &state,
                        session_id,
                        run_id,
                        vec![texture_change(revision)],
                        false,
                        0,
                    )
                    .await
                    {
                        eprintln!("Failed to publish live texture invalidation: {error}");
                    }
                }
            }

            let window_ms = state
                .current_live_realtime_policy
                .read()
                .await
                .effective
                .lifecycle_coalesce_ms;
            // Throttle bursts without a periodic timer when there are no updates.
            if window_ms > 0 {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(u64::from(window_ms))) => {}
                    result = closed.changed() => {
                        if result.is_err() || *closed.borrow() {
                            break;
                        }
                    }
                }
            }
            tokio::select! {
                result = revisions.changed() => {
                    if result.is_err() {
                        break;
                    }
                }
                result = closed.changed() => {
                    if result.is_err() || *closed.borrow() {
                        break;
                    }
                }
            }
        }
        state.live_textures.release_realtime_listener();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schemas::realtime::LiveRealtimeServerEvent;

    async fn next_texture_event(
        rx: &mut tokio::sync::broadcast::Receiver<crate::types::CurrentLiveRealtimeEvent>,
    ) -> LiveRealtimeServerEvent {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let record = rx.recv().await.expect("realtime channel remains open");
                let event: LiveRealtimeServerEvent =
                    serde_json::from_str(&record.json).expect("valid realtime event");
                if let LiveRealtimeServerEvent::ResourceBatchChanged { ref payload, .. } = event {
                    if payload
                        .changes
                        .iter()
                        .any(|change| matches!(change.resource, RealtimeResourceName::LiveTextures))
                    {
                        return event;
                    }
                }
            }
        })
        .await
        .expect("texture invalidation must be published")
    }

    #[tokio::test]
    async fn texture_revisions_publish_to_owner_replay_without_polling() {
        let owner = crate::router_v2::tests::test_app_state_with_live_session().await;
        let other = crate::router_v2::tests::test_app_state_with_live_session().await;
        let mut events = owner.current_live_realtime_events.subscribe();
        let mut other_events = other.current_live_realtime_events.subscribe();
        start(owner.clone());
        start(owner.clone());
        let initial = next_texture_event(&mut events).await;
        let LiveRealtimeServerEvent::ResourceBatchChanged {
            session_id,
            contract_version,
            payload,
            ..
        } = initial
        else {
            unreachable!()
        };
        assert_eq!(session_id, "test-session");
        assert_eq!(contract_version, "1.0.0");
        assert_eq!(
            serde_json::to_value(&payload.changes[0]).unwrap(),
            serde_json::json!({
                "resource": "live_textures",
                "revision": 1,
                "resource_id": "collection",
                "recommended_fetch": "/v2/sessions/current/analysis/textures"
            })
        );
        let rev = owner.live_textures.bump_revision();
        owner.live_textures.bump_revision();
        let final_rev = owner.live_textures.current_revision();
        assert!(final_rev > rev);
        let mut seen = 0;
        while seen < final_rev {
            let event = next_texture_event(&mut events).await;
            if let LiveRealtimeServerEvent::ResourceBatchChanged { payload, .. } = event {
                seen = payload.changes[0].revision;
            }
        }
        assert!(
            other_events.try_recv().is_err(),
            "other sessions must stay isolated"
        );
        let replay = owner.current_live_realtime_replay.lock().await;
        assert!(replay.iter().any(|record| {
            let Ok(LiveRealtimeServerEvent::ResourceBatchChanged { payload, .. }) =
                serde_json::from_str::<LiveRealtimeServerEvent>(&record.json)
            else {
                return false;
            };
            payload.changes.iter().any(|change| {
                matches!(change.resource, RealtimeResourceName::LiveTextures)
                    && change.revision == final_rev
            })
        }));
        drop(replay);
        owner.closed_tx.send_replace(true);
    }
}
