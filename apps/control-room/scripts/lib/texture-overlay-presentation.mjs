// A DOM/rAF observation. Two callbacks allow a paint opportunity between them.
// This does not measure physical display output or GPU completion.
export function installTextureOverlayPresentationProbe({limit = 48} = {}, env = globalThis) {
  limit = Math.max(1, Math.min(48, Math.trunc(limit) || 48));
  const doc = env.document;
  const samples = [];
  const seen = new Set();
  let current = null, raf = null, stopped = false, dropped = 0;
  const clock = () => ({unix:env.Date.now(), perf:env.performance.timeOrigin + env.performance.now()});
  const visible = scene => {
    const canvas = scene?.querySelector("canvas");
    if (doc.visibilityState !== "visible" || !scene?.isConnected || !canvas ||
        canvas.width <= 0 || canvas.height <= 0) return false;
    const rect = canvas.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0 || rect.right <= 0 || rect.bottom <= 0 ||
        rect.left >= env.innerWidth || rect.top >= env.innerHeight) return false;
    for (let node = canvas; node && node.nodeType === 1; node = node.parentElement) {
      const style = env.getComputedStyle(node);
      if (style.display === "none" || style.visibility === "hidden" ||
          style.visibility === "collapse" || Number(style.opacity) === 0 || node.hidden) return false;
    }
    return true;
  };
  const cancel = () => { if (raf !== null) env.cancelAnimationFrame(raf); raf = null; };
  const inspect = () => {
    if (stopped) return;
    const scene = doc.querySelector(".fm-viewport-3d[data-texture-overlay]");
    const id = scene?.dataset.textureOverlay;
    const count = Number(scene?.dataset.textureMarkerCount);
    if (!id?.startsWith("live:") || !Number.isSafeInteger(count) || count <= 0) {
      cancel(); current = null; return;
    }
    if (!current || current.id !== id || current.scene !== scene) {
      cancel();
      const received = clock();
      current = {id,scene,received,domVisible:visible(scene)};
    }
    if (seen.has(id) || raf !== null || !visible(scene)) return;
    const candidate = current;
    raf = env.requestAnimationFrame(() => {
      raf = null;
      if (stopped || current !== candidate || !visible(scene) || scene.dataset.textureOverlay !== id) return;
      raf = env.requestAnimationFrame(() => {
        raf = null;
        if (stopped || current !== candidate || !visible(scene) || scene.dataset.textureOverlay !== id) return;
        const markerCount = Number(scene.dataset.textureMarkerCount);
        if (!Number.isSafeInteger(markerCount) || markerCount <= 0 || seen.has(id)) return;
        const presented = clock();
        samples.push({overlay_id:id,marker_count:markerCount,dom_received_unix_ms:candidate.received.unix,
          dom_received_perf_unix_ms:candidate.received.perf,presented_unix_ms:presented.unix,
          presented_perf_unix_ms:presented.perf,dom_visible:candidate.domVisible,visible:true});
        seen.add(id);
        if (samples.length > limit) { seen.delete(samples.shift().overlay_id); dropped++; }
      });
    });
  };
  const observer = new env.MutationObserver(records => {
    const scene = doc.querySelector(".fm-viewport-3d[data-texture-overlay]");
    if (!scene || records.some(record => {
      const target = record.target;
      return target.nodeType === 1 && (target === scene || scene.contains(target) || target.contains(scene));
    })) inspect();
  });
  observer.observe(doc.documentElement, {subtree:true,childList:true,attributes:true,
    attributeFilter:["data-texture-overlay","data-texture-marker-count","class","style","hidden"]});
  doc.addEventListener("visibilitychange", inspect);
  inspect();
  return {stop() {
    if (!stopped) {
      stopped = true; observer.disconnect(); doc.removeEventListener("visibilitychange", inspect); cancel();
    }
    return {basis:"two_request_animation_frames",presentations:samples.slice(),dropped};
  }};
}

// Read frame metadata only after the presentation observer has stopped. Retention
// is bounded and missing historical frames remain explicitly unavailable.
export async function enrichTexturePresentations(samples, identity, readFrame) {
  const cache = new Map();
  const bounded = samples.slice(0, 48);
  for (const sample of bounded) {
    const id = sample.overlay_id;
    if (cache.has(id)) continue;
    const parts = typeof id === "string" ? id.split(":") : [];
    let metadata = {frame_read_status:"identity_unverified",step:null,time_s:null,
      handoff_unix_ms:null,published_at_unix_ms:null};
    if (parts.length === 3 && parts[0] === "live" && parts[1] === identity.monitorId && parts[2] &&
        identity.sessionId && Number.isSafeInteger(identity.sessionEpoch) &&
        Number.isSafeInteger(identity.segmentId) && identity.generationId) {
      try {
        const response = await readFrame(parts[1], parts[2]);
        if (response.status === 404 || response.status === 410) {
          metadata.frame_read_status = "not_retained";
        } else if (response.status !== 200 || !response.data) {
          metadata.frame_read_status = "unavailable";
        } else {
          const data = response.data;
          if (data.monitor_id === parts[1] && data.frame_id === parts[2] &&
              data.session_id === identity.sessionId && data.session_epoch === identity.sessionEpoch &&
              data.domain_generation_id === identity.generationId && data.segment_id === identity.segmentId &&
              data.support?.object_id === identity.objectId &&
              Number.isSafeInteger(data.source_step) && data.source_step >= 0 &&
              Number.isFinite(data.source_time_s) && data.source_time_s >= 0) {
            metadata = {frame_read_status:"available",step:data.source_step,time_s:data.source_time_s,
              handoff_unix_ms:Number.isFinite(data.handoff_unix_ms) ? data.handoff_unix_ms : null,
              published_at_unix_ms:Number.isFinite(data.published_at_unix_ms) ? data.published_at_unix_ms : null};
          } else metadata.frame_read_status = "identity_unverified";
        }
      } catch {
        metadata.frame_read_status = "unavailable";
      }
    }
    cache.set(id, metadata);
  }
  return bounded.map(sample => ({...sample,...cache.get(sample.overlay_id)}));
}
