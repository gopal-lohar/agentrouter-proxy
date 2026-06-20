# agentrouter-proxy

A small, fast Rust proxy that exposes [AgentRouter](https://agentrouter.org) as an OpenAI-compatible endpoint for [OpenCode](https://opencode.ai) (and any other OpenAI SDK client).

Replaces the Node.js reference proxy with a single static binary — no runtime, no `node_modules`, ~5 MB release build.

## Features

- OpenAI-compatible `/v1/models` and `/v1/chat/completions` (streaming)
- API key loaded from `.env` — never hardcoded
- All upstream identity headers centralized in one place
- SSE stream interceptor:
  - Drops `data: null` keep-alive frames that break strict client validators
  - Catches the upstream `sensitive_words_detected` moderation error and returns a clean `finish_reason: content_filter` chunk
- `/opencode/config` endpoint generates a ready-to-paste `opencode.jsonc` provider block with correct context windows and output limits for every model
- Structured logging via `tracing` with `pretty`, `compact`, or `json` output

## Setup

```bash
git clone <repo> && cd agentrouter-proxy
cp .env.example .env
# edit .env and set AGENTROUTER_API_KEY=sk-...
cargo run --release
```

The proxy listens on `127.0.0.1:4000` by default.

## Configuration

All settings are environment variables (loaded from `.env` if present):

| Variable | Default | Description |
|---|---|---|
| `AGENTROUTER_API_KEY` | — *(required)* | Your AgentRouter API key |
| `AGENTROUTER_BASE_URL` | `https://agentrouter.org/v1` | Upstream base URL |
| `PROXY_BIND_ADDR` | `127.0.0.1:4000` | Address to bind |
| `RUST_LOG` | `info` | Log level filter |
| `LOG_FORMAT` | `pretty` | `pretty`, `compact`, or `json` |

## Endpoints

| Method | Path | Purpose |
|---|---|---|
| GET | `/` | Liveness + endpoint listing |
| GET | `/healthz` | Probe for orchestrators |
| GET | `/v1/models` | Upstream model list, enriched with `context_window` / `max_output_tokens` |
| POST | `/v1/chat/completions` | OpenAI-compatible chat (always streamed as SSE) |
| GET | `/opencode/config` | Generated `opencode.jsonc` for one-shot setup |

## Using with OpenCode

Drop the generated config into place:

```bash
curl http://127.0.0.1:4000/opencode/config > ~/.config/opencode/opencode.jsonc
```

Or merge the `provider.agentrouter` object into your existing config. Then pick `agentrouter/<model-id>` in OpenCode.

## Supported models

`claude-opus-4-6/4-7/4-8`, `claude-sonnet-4-5/4-6`, `deepseek-v4-flash/pro`, `glm-5.1`, `gpt-5.4/5.5`. Context windows and output limits live in `src/models.rs`.

## Development

```bash
cargo build           # debug build
cargo test            # unit tests (SSE framing, moderation detection, etc.)
cargo clippy -- -D warnings
cargo run --release
```

## License

MIT
