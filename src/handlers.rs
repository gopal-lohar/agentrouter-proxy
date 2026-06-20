use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Map, Value, json};

use crate::{
    AppState,
    error::{ProxyError, ProxyResult},
    models,
    sse::ModeratedSseStream,
};

/// `GET /` — liveness check.
pub async fn root() -> Json<Value> {
    Json(json!({
        "status": "ok",
        "message": "AgentRouter Proxy Running",
        "endpoints": [
            "/healthz",
            "/v1/models",
            "/v1/chat/completions",
            "/opencode/config",
        ],
    }))
}

/// `GET /healthz` — minimal probe for orchestrators.
pub async fn healthz() -> (StatusCode, &'static str) {
    (StatusCode::OK, "ok")
}

/// `GET /v1/models` — pass-through to upstream `/models`, enriched with the
/// `context_window` / `max_output_tokens` fields from our local registry so
/// OpenAI-compatible clients can size requests correctly.
pub async fn list_models(State(state): State<AppState>) -> ProxyResult<Json<Value>> {
    let url = state.upstream.url("models");
    tracing::debug!(%url, "listing models");

    let response = state.upstream.client().get(&url).send().await?;
    let status = response.status();
    let body_bytes = response.bytes().await?;

    if !status.is_success() {
        return Err(ProxyError::from_upstream_body(
            status,
            String::from_utf8_lossy(&body_bytes).into_owned(),
        ));
    }

    let mut json: Value = serde_json::from_slice(&body_bytes)
        .map_err(|e| ProxyError::Internal(anyhow::anyhow!("invalid upstream JSON: {e}")))?;

    enrich_models_payload(&mut json);
    Ok(Json(json))
}

/// Walks an upstream `/v1/models` payload and attaches our metadata in-place.
/// Unknown ids are left untouched.
fn enrich_models_payload(payload: &mut Value) {
    let Some(arr) = payload.get_mut("data").and_then(Value::as_array_mut) else {
        return;
    };

    for entry in arr.iter_mut() {
        let Some(obj) = entry.as_object_mut() else {
            continue;
        };
        let id = obj.get("id").and_then(Value::as_str).map(str::to_owned);
        let Some(id) = id else { continue };
        let Some(spec) = models::lookup(&id) else {
            tracing::debug!(model = %id, "no local metadata for upstream model");
            continue;
        };
        obj.insert(
            "context_window".into(),
            Value::Number(spec.context_window.into()),
        );
        obj.insert(
            "max_output_tokens".into(),
            Value::Number(spec.max_output_tokens.into()),
        );
        obj.insert(
            "display_name".into(),
            Value::String(spec.display_name.into()),
        );
    }
}

/// `GET /opencode/config` — dynamically generated `opencode.jsonc` provider
/// block. Drop it into `~/.config/opencode/opencode.jsonc` (or merge the
/// `provider.agentrouter` object) to register every model the upstream
/// supports, with correct context windows.
pub async fn opencode_config(State(state): State<AppState>) -> Json<Value> {
    let base_url = format!("http://{}/v1", state.config.bind_addr);

    let mut model_map = Map::new();
    for spec in models::all() {
        if !spec.supports_openai {
            continue;
        }
        model_map.insert(
            spec.id.to_string(),
            json!({
                "name": spec.display_name,
                "id": spec.id,
                "limit": {
                    "context": spec.context_window,
                    "output": spec.max_output_tokens,
                },
            }),
        );
    }

    Json(json!({
        "$schema": "https://opencode.ai/config.json",
        "provider": {
            "agentrouter": {
                "name": "AgentRouter",
                "npm": "@ai-sdk/openai-compatible",
                "options": {
                    "baseURL": base_url,
                    "apiKey": "dummy",
                },
                "models": model_map,
            }
        }
    }))
}

/// `POST /v1/chat/completions` — forwards to upstream and streams SSE back.
///
/// Always coerces `stream: true` (matching the JS reference) so OpenCode
/// receives a uniform server-sent-events response. The stream is piped
/// through [`ModeratedSseStream`], which intercepts the upstream's
/// `sensitive_words_detected` error frames and substitutes a clean
/// `finish_reason: content_filter` notice.
pub async fn chat_completions(
    State(state): State<AppState>,
    Json(mut body): Json<Value>,
) -> Result<Response, ProxyError> {
    let messages = body.get("messages");
    if !matches!(messages, Some(Value::Array(arr)) if !arr.is_empty()) {
        return Err(ProxyError::BadRequest(
            "missing or empty `messages` field".into(),
        ));
    }

    let model = body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();

    body["stream"] = Value::Bool(true);

    let url = state.upstream.url("chat/completions");
    tracing::debug!(%url, %model, "forwarding chat completion");

    let upstream_response = state
        .upstream
        .client()
        .post(&url)
        .json(&body)
        .send()
        .await?;

    let status = upstream_response.status();

    if !status.is_success() {
        let body = upstream_response.bytes().await.unwrap_or_default();
        let body_str = String::from_utf8_lossy(&body).into_owned();
        // `from_upstream_body` upgrades to `ProxyError::Moderated` if the
        // body carries the sensitive-words code; otherwise we return the
        // raw upstream envelope.
        return Err(ProxyError::from_upstream_body(status, body_str));
    }

    let raw_stream = upstream_response.bytes_stream();
    let stream = ModeratedSseStream::new(raw_stream, model);
    let body = axum::body::Body::from_stream(stream);

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(header::CONNECTION, HeaderValue::from_static("keep-alive"));
    // Disable proxy buffering (e.g. nginx) so chunks reach the client live.
    headers.insert(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );

    Ok((StatusCode::OK, headers, body).into_response())
}
