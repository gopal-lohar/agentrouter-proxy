use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use thiserror::Error;

use crate::sse::SENSITIVE_WORDS_CODE;

#[derive(Debug, Error)]
pub enum ProxyError {
    #[error("invalid request: {0}")]
    BadRequest(String),

    #[error("content blocked by upstream moderation filter")]
    Moderated,

    #[error("upstream returned status {status}: {body}")]
    Upstream { status: StatusCode, body: String },

    #[error("network error talking to upstream: {0}")]
    Network(#[from] reqwest::Error),

    #[error("internal error: {0}")]
    Internal(#[from] anyhow::Error),
}

impl ProxyError {
    fn status(&self) -> StatusCode {
        match self {
            ProxyError::BadRequest(_) => StatusCode::BAD_REQUEST,
            // 400 keeps OpenCode from treating moderation as a transient
            // upstream failure that should be retried.
            ProxyError::Moderated => StatusCode::BAD_REQUEST,
            ProxyError::Upstream { status, .. } => *status,
            ProxyError::Network(_) => StatusCode::BAD_GATEWAY,
            ProxyError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    fn error_type(&self) -> &'static str {
        match self {
            ProxyError::BadRequest(_) => "invalid_request_error",
            ProxyError::Moderated => "content_filter_error",
            ProxyError::Upstream { .. } => "upstream_error",
            ProxyError::Network(_) => "network_error",
            ProxyError::Internal(_) => "proxy_error",
        }
    }

    /// Inspect a raw upstream error body and, if it carries the
    /// `sensitive_words_detected` code, return [`ProxyError::Moderated`].
    /// Otherwise return the original [`ProxyError::Upstream`] envelope.
    pub fn from_upstream_body(status: StatusCode, body: String) -> Self {
        if let Ok(value) = serde_json::from_str::<Value>(&body)
            && crate::sse::detect_moderation_code(&value).is_some()
        {
            return ProxyError::Moderated;
        }
        ProxyError::Upstream { status, body }
    }
}

impl IntoResponse for ProxyError {
    fn into_response(self) -> Response {
        let status = self.status();
        let error_type = self.error_type();
        let message = match &self {
            ProxyError::Moderated => {
                "Content blocked by upstream moderation filter. Please rephrase your request.".to_string()
            }
            other => other.to_string(),
        };

        // Log server-side details; respond with an OpenAI-style error envelope.
        match &self {
            ProxyError::Internal(e) => tracing::error!(error = ?e, "internal error"),
            ProxyError::Network(e) => tracing::error!(error = ?e, "upstream network error"),
            ProxyError::Upstream { status, body } => {
                tracing::warn!(%status, body = %body, "upstream error response")
            }
            ProxyError::Moderated => tracing::warn!(
                code = SENSITIVE_WORDS_CODE,
                "upstream moderation filter triggered (pre-stream)"
            ),
            ProxyError::BadRequest(msg) => tracing::debug!(%msg, "bad request"),
        }

        let mut error_body = json!({
            "message": message,
            "type": error_type,
            "code": status.as_u16(),
        });
        if matches!(self, ProxyError::Moderated) {
            error_body["param"] = Value::String("messages".into());
            error_body["upstream_code"] = Value::String(SENSITIVE_WORDS_CODE.into());
        }

        let body = Json(json!({ "error": error_body }));
        (status, body).into_response()
    }
}

pub type ProxyResult<T> = std::result::Result<T, ProxyError>;
