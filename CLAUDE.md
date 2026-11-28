# CLAUDE.md

<!-- handoff:learnings:begin -->
## Session Learnings (auto-updated by handoff)

### Implicit Rules
- Talk to user only in Brazilian Portuguese
- Stack: Rust backend, PowerShell scripts, Python only via uv/ruff, Node only via bun; no CrewAI/LangChain/OpenAI SDK
- wrangler pinned bunx wrangler@4.164.0
- QWM_ADMIN_TOKEN user env var (never print); read via [Environment]::GetEnvironmentVariable('QWM_ADMIN_TOKEN','User')
- Cloudflare API token for scripts: bunx wrangler auth token (never print)
- Model claude-opus-5-5, anthropic-version 2026-10-21, beta server-side-fallback-2026-07-01
- Product/strategy questions may go to Dr. King (POST /api/agentes/ceo); approvals, deploys of new scope, secrets, payments stay with user
- Media binaries out of git; originals in C:\Users\agronet\OneDrive\quoteawarmarket
- Never use leandro@agronet.io; ask which Google account

### Key Decisions
- Decision: infra fixed Rust + Python only via uv — Reason: user explicit; external plans using CrewAI/OpenAI/pip/Node get reimplemented in Rust
- Decision: Dr. King stays CEO, 29 roles = directorate functions marked OPERANDO/planejada — Reason: user chose 'Dr. King, expandir'; avoids fake agents without data
- Decision: money math only in qwm-core via tools — Reason: LLM arithmetic unreliable for billing
- Decision: human approval for contracts, bids submission, external messages always; lance/adjudicação by alçada default 0 — Reason: approved Phase 1 condition 7
- Decision: no model/provider change (AI Gateway, Workers AI) in prod without user authorization — Reason: Phase 1 condition 9
- Decision: do not touch Mercado Cotação / Paulo's Supabase without specific authorization — Reason: Phase 1 approval text
- Decision: audit failure aborts agent — Reason: immutable trail requirement
- Decision: PNCP scan deterministic, no LLM — Reason: zero token cost, reproducible
- Decision: deploy agents only via scripts/publicar-agentes.ps1 — Reason: tests + smoke + auto rollback (condition 8)
- Decision: secrets entered only by user via scripts/configurar-segredos.ps1 and scripts/definir-chave-local.ps1 — Reason: credential safety rule

<!-- handoff:learnings:end -->
