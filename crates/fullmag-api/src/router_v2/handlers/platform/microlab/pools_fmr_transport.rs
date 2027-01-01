//! Command-bound transport for certified field-map shards.
use super::*;
use crate::router_v2::handlers::sessions::fmr_study::{
    HandoffPayload, HandoffPin, MAX_HANDOFF_BYTES,
};

fn failure(message: impl Into<String>) -> ShardExecError {
    let message = message.into();
    ShardExecError::Deterministic {
        summary: message.clone(),
        details: message,
    }
}

fn valid_pin(pin: &HandoffPin) -> bool {
    let hash = pin
        .content_sha256
        .strip_prefix("sha256:")
        .unwrap_or(&pin.content_sha256);
    hash.len() == 64
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
        && !pin.artifact_id.is_empty()
        && pin.artifact_id.len() <= 256
        && pin
            .artifact_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.'))
}

fn scoped(req: reqwest::RequestBuilder, scope: &Option<String>) -> reqwest::RequestBuilder {
    match scope {
        Some(scope) => req.header(SESSION_SCOPE_HEADER, scope),
        None => req,
    }
}

async fn bounded_json<T: serde::de::DeserializeOwned>(
    mut response: reqwest::Response,
    stage: &'static str,
    limit: usize,
) -> Result<T, ShardExecError> {
    if !response.status().is_success() {
        return Err(classify_http_failure(response, stage).await);
    }
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err(failure(format!(
            "{stage} exceeds the {limit}-byte transport limit."
        )));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| ShardExecError::Transient(e.to_string()))?
    {
        if chunk.len() > limit.saturating_sub(bytes.len()) {
            return Err(failure(format!(
                "{stage} exceeds the {limit}-byte transport limit."
            )));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|e| failure(format!("Invalid {stage}: {e}")))
}

// One verified CAS reference per warm session. The source digest is computed
// by the staged-file reader, including on retries. Never cache envelope bytes.
pub(super) struct ImportedRelax {
    source_sha256: String,
    scope: String,
    pin: HandoffPin,
}

impl ImportedRelax {
    fn lookup(&self, source: &str, scope: Option<&str>) -> Option<&HandoffPin> {
        (scope == Some(self.scope.as_str()) && self.source_sha256 == source).then_some(&self.pin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_handoff_is_bound_to_both_scope_and_verified_content() {
        let cached = ImportedRelax {
            source_sha256: "a".repeat(64),
            scope: "first".into(),
            pin: HandoffPin { artifact_id: "state".into(), content_sha256: "b".repeat(64) },
        };
        assert!(cached.lookup(&"a".repeat(64), Some("first")).is_some());
        assert!(cached.lookup(&"c".repeat(64), Some("first")).is_none());
        assert!(cached.lookup(&"a".repeat(64), Some("other")).is_none());
        assert!(cached.lookup(&"a".repeat(64), None).is_none());
    }

    #[test]
    fn handoff_pin_cannot_inject_script_or_path_syntax() {
        let mut pin = HandoffPin {
            artifact_id: "fem-relax-123".into(),
            content_sha256: "a".repeat(64),
        };
        assert!(valid_pin(&pin));
        pin.artifact_id = "x'\nimport os".into();
        assert!(!valid_pin(&pin));
        pin.artifact_id = "fem-relax-123".into();
        pin.content_sha256 = "../".repeat(22);
        assert!(!valid_pin(&pin));
    }
}

pub(super) async fn bind_script(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    scope: &mut Option<String>,
    spec: &ResolvedShardSpec,
    carried: &[ResolvedStagedFile],
    local: bool,
    cached: &mut Option<ImportedRelax>,
) -> Result<(String, Option<String>), ShardExecError> {
    let script = &spec.script_source;
    if !script.contains("__FULLMAG_RELAX_HANDOFF_ARTIFACT_ID__") {
        return Ok((script.clone(), None));
    }
    let mut inputs = spec.input_files.iter().chain(carried).filter(|f| {
        matches!(
            f.remote_rel_path.as_str(),
            "m_seed.json" | "m_equilibrium.json"
        )
    });
    let input = inputs
        .next()
        .ok_or_else(|| failure("FMR handoff input is missing."))?;
    if inputs.next().is_some() {
        return Err(failure("FMR handoff input is ambiguous."));
    }
    if !local {
        if let Some(pin) = cached.as_ref().and_then(|entry| entry.lookup(&input.sha256, scope.as_deref())) {
            return bind_pin(script, pin);
        }
    }
    let value: serde_json::Value = serde_json::from_slice(&input.bytes)
        .map_err(|_| failure("Invalid FMR handoff transport."))?;
    let pin: HandoffPin = if value.get("payload_base64").is_some() {
        let payload: HandoffPayload =
            serde_json::from_value(value).map_err(|_| failure("Invalid FMR handoff envelope."))?;
        if payload.payload_base64.len() > MAX_HANDOFF_BYTES.div_ceil(3) * 4 {
            return Err(failure(format!(
                "FMR handoff exceeds the portable transport limit of {MAX_HANDOFF_BYTES} bytes."
            )));
        }
        let bytes = BASE64_STANDARD
            .decode(&payload.payload_base64)
            .map_err(|_| failure("Invalid FMR handoff base64."))?;
        let expected = sha256_hex(&bytes);
        let request = scoped(
            client
                .post(format!(
                    "{base}/v2/sessions/current/simulation/certified-relax-handoffs/import"
                ))
                .bearer_auth(token)
                .json(&payload),
            scope,
        );
        let response = send_worker_request(request, scope).await?;
        let pin: HandoffPin = parse_worker_json(response, "certified handoff import").await?;
        if pin
            .content_sha256
            .strip_prefix("sha256:")
            .unwrap_or(&pin.content_sha256)
            != expected
        {
            return Err(failure(
                "Imported FMR handoff digest differs from its export.",
            ));
        }
        pin
    } else {
        if !local {
            return Err(failure("Remote FMR execution requires a signed handoff."));
        }
        serde_json::from_value(value)
            .map_err(|_| failure("Invalid local FMR handoff reference."))?
    };
    let bound = bind_pin(script, &pin)?;
    if !local {
        *cached = scope.as_ref().map(|value| ImportedRelax {
            source_sha256: input.sha256.clone(),
            scope: value.clone(),
            pin,
        });
    }
    Ok(bound)
}

fn bind_pin(script: &str, pin: &HandoffPin) -> Result<(String, Option<String>), ShardExecError> {
    if !valid_pin(pin) {
        return Err(failure("Invalid FMR handoff CAS pin."));
    }
    let script = script
        .replace("__FULLMAG_RELAX_HANDOFF_ARTIFACT_ID__", &pin.artifact_id)
        .replace(
            "__FULLMAG_RELAX_HANDOFF_CONTENT_SHA256__",
            &pin.content_sha256,
        );
    if script.contains("__FULLMAG_RELAX_HANDOFF_") {
        return Err(failure("Unresolved FMR handoff placeholder."));
    }
    Ok((script, Some(pin.content_sha256.clone())))
}

pub(super) async fn export_output(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    scope: &mut Option<String>,
    command_id: &str,
    parameters: &serde_json::Value,
    local: bool,
    out: &Path,
    imported_pin: Option<&str>,
) -> Result<Vec<PoolOutputFile>, ShardExecError> {
    let stage = parameters["fmr_stage"]
        .as_str()
        .ok_or_else(|| failure("Missing FMR stage."))?;
    let (name, value) = match stage {
        "relax" => {
            let endpoint = if local {
                "certified-relax-reference"
            } else {
                "certified-relax-handoff"
            };
            let request = scoped(
                client
                    .get(format!(
                        "{base}/v2/sessions/current/simulation/commands/{command_id}/{endpoint}"
                    ))
                    .bearer_auth(token),
                scope,
            );
            let response = send_worker_request(request, scope).await?;
            let value: serde_json::Value =
                bounded_json(response, "certified relax export", MAX_INPUT_FILE_BYTES).await?;
            if local {
                let pin: HandoffPin = serde_json::from_value(value.clone())
                    .map_err(|_| failure("Invalid exported handoff reference."))?;
                if !valid_pin(&pin) {
                    return Err(failure("Invalid exported handoff pin."));
                }
            } else {
                let payload: HandoffPayload = serde_json::from_value(value.clone())
                    .map_err(|_| failure("Invalid exported handoff envelope."))?;
                if BASE64_STANDARD
                    .decode(payload.payload_base64)
                    .map_or(true, |v| v.is_empty())
                {
                    return Err(failure("Empty or invalid exported handoff."));
                }
            }
            ("m_final.json", value)
        }
        "rf" => {
            let request = scoped(
                client
                    .get(format!(
                        "{base}/v2/sessions/current/simulation/commands/{command_id}/fmr-band"
                    ))
                    .bearer_auth(token),
                scope,
            );
            let response = send_worker_request(request, scope).await?;
            let mut band: FmrBand =
                bounded_json(response, "accepted FMR band", MAX_INPUT_FILE_BYTES).await?;
            let case = parameters["case_index"]
                .as_u64()
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| failure("Missing FMR case index."))?;
            let indices = parameters["fmr_frequency_indices"]
                .as_array()
                .ok_or_else(|| failure("Missing FMR indices."))?;
            let frequencies = parameters["fmr_frequencies_hz"]
                .as_array()
                .ok_or_else(|| failure("Missing FMR frequencies."))?;
            if band.schema_version != "fullmag.fmr.band.v1"
                || band.command_id != command_id
                || band.stage_id != parameters["stage_id"].as_str().unwrap_or("")
                || band.points.len() != indices.len()
                || band.points.len() != frequencies.len()
                || imported_pin.is_none_or(|pin| pin != band.handoff_sha256)
            {
                return Err(failure(
                    "Accepted FMR band differs from the requested stage or handoff.",
                ));
            }
            for (ordinal, point) in band.points.iter_mut().enumerate() {
                let index = indices[ordinal]
                    .as_u64()
                    .and_then(|v| usize::try_from(v).ok())
                    .ok_or_else(|| failure("Invalid FMR frequency index."))?;
                let hz = frequencies[ordinal]
                    .as_f64()
                    .ok_or_else(|| failure("Invalid FMR frequency."))?;
                if point.frequency_index != ordinal
                    || point.frequency_hz.to_bits() != hz.to_bits()
                    || !point.converged
                    || !point.physical_power_density
                {
                    return Err(failure(
                        "Accepted FMR point differs from the requested grid.",
                    ));
                }
                point.frequency_index = index;
            }
            band.case_index = case;
            (
                "fmr_band.json",
                serde_json::to_value(band).map_err(|_| failure("Cannot serialize FMR band."))?,
            )
        }
        _ => return Err(failure("Unknown FMR stage.")),
    };
    let bytes = serde_json::to_vec(&value).map_err(|_| failure("Cannot encode FMR output."))?;
    if bytes.len() > MAX_INPUT_FILE_BYTES {
        return Err(failure("FMR output exceeds transport limit."));
    }
    write_confined_output_atomic(out, name, &bytes)
        .map_err(|e| failure(format!("Cannot persist FMR output: {e}")))?;
    Ok(vec![PoolOutputFile {
        path: name.into(),
        size: bytes.len() as u64,
        sha256: Some(sha256_hex(&bytes)),
    }])
}
