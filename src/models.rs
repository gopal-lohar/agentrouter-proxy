//! Static metadata for every model exposed by the upstream AgentRouter.
//!
//! The upstream `/v1/models` endpoint returns ids and capability tags but no
//! token-window information. OpenCode (and most clients) needs to know each
//! model's context window and maximum output tokens to apply correct
//! truncation and token-budget logic, so we keep a vetted table here and
//! merge it onto the upstream payload at request time.
//!
//! Values track the published limits of each model's upstream vendor:
//!   * Anthropic Claude 4 family — 200k context / 32k–64k output
//!   * DeepSeek V3 family        — 128k context / 8k output
//!   * Zhipu GLM-4/5 family      — 128k context / 8k output
//!   * OpenAI GPT-5 family       — 256k context / 16k output
//!
//! When the upstream eventually publishes its own metadata we should switch
//! to fetching it; until then, this table is the single source of truth.

use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy)]
pub struct ModelSpec {
    pub id: &'static str,
    /// Human-friendly label for UIs.
    pub display_name: &'static str,
    /// Maximum tokens the model can read in a single request.
    pub context_window: u32,
    /// Maximum tokens the model is allowed to generate per response.
    pub max_output_tokens: u32,
    /// True if the model can be invoked via Anthropic's `/messages` schema.
    /// Reserved for future Anthropic-compatible routing; not yet consumed.
    #[allow(dead_code)]
    pub supports_anthropic: bool,
    /// True if the model is exposed via OpenAI-compatible `/chat/completions`.
    pub supports_openai: bool,
}

const MODELS: &[ModelSpec] = &[
    // --- Anthropic Claude 4 family --------------------------------------
    ModelSpec {
        id: "claude-opus-4-6",
        display_name: "Claude Opus 4.6",
        context_window: 200_000,
        max_output_tokens: 32_000,
        supports_anthropic: true,
        supports_openai: true,
    },
    ModelSpec {
        id: "claude-opus-4-7",
        display_name: "Claude Opus 4.7",
        context_window: 200_000,
        max_output_tokens: 32_000,
        supports_anthropic: true,
        supports_openai: true,
    },
    ModelSpec {
        id: "claude-opus-4-8",
        display_name: "Claude Opus 4.8",
        context_window: 200_000,
        max_output_tokens: 32_000,
        supports_anthropic: true,
        supports_openai: true,
    },
    ModelSpec {
        id: "claude-sonnet-4-5",
        display_name: "Claude Sonnet 4.5",
        context_window: 200_000,
        max_output_tokens: 64_000,
        supports_anthropic: true,
        supports_openai: true,
    },
    ModelSpec {
        id: "claude-sonnet-4-6",
        display_name: "Claude Sonnet 4.6",
        context_window: 200_000,
        max_output_tokens: 64_000,
        supports_anthropic: true,
        supports_openai: true,
    },
    // --- DeepSeek V4 family ---------------------------------------------
    ModelSpec {
        id: "deepseek-v4-flash",
        display_name: "DeepSeek V4 Flash",
        context_window: 128_000,
        max_output_tokens: 8_192,
        supports_anthropic: false,
        supports_openai: true,
    },
    ModelSpec {
        id: "deepseek-v4-pro",
        display_name: "DeepSeek V4 Pro",
        context_window: 128_000,
        max_output_tokens: 8_192,
        supports_anthropic: false,
        supports_openai: true,
    },
    // --- Zhipu GLM ------------------------------------------------------
    ModelSpec {
        id: "glm-5.1",
        display_name: "GLM 5.1",
        context_window: 128_000,
        max_output_tokens: 8_192,
        supports_anthropic: false,
        supports_openai: true,
    },
    // --- OpenAI GPT-5 family --------------------------------------------
    ModelSpec {
        id: "gpt-5.4",
        display_name: "GPT 5.4",
        context_window: 256_000,
        max_output_tokens: 16_384,
        supports_anthropic: false,
        supports_openai: true,
    },
    ModelSpec {
        id: "gpt-5.5",
        display_name: "GPT 5.5",
        context_window: 256_000,
        max_output_tokens: 16_384,
        supports_anthropic: false,
        supports_openai: true,
    },
];

/// Look up a model spec by id (case-sensitive, matches upstream ids).
pub fn lookup(id: &str) -> Option<&'static ModelSpec> {
    static INDEX: OnceLock<HashMap<&'static str, &'static ModelSpec>> = OnceLock::new();
    INDEX
        .get_or_init(|| MODELS.iter().map(|m| (m.id, m)).collect())
        .get(id)
        .copied()
}

/// All registered models, in deterministic order.
pub fn all() -> &'static [ModelSpec] {
    MODELS
}
