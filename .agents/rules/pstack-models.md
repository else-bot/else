# Pstack model configuration

This repository's role choices override pstack's defaults and any user-level
`pstack-models.mdc` or `pstack-models.md`. Edit this file directly to change
presets and role assignments. The effort is set per preset below. Keep the
configured effort when delegating.

Only Claude models run here. Do not use GPT, Codex, or other OpenAI models
for any role, including coordination, review, judging, and arena or
architect seats. Opus medium is the default for coordination, coding,
explanations, and synthesis. Fable high provides independent design and
review. Use Opus high only when the user requests it.

Role values are preset names, not API model IDs. Resolve each name through
this table before spawning an agent. Panel lists run one agent per entry,
so a repeated preset means several independent agents on that preset.

The JSON records the T3 `delegate_task` target for each preset. Claude uses
`effort` for its reasoning level. Recheck provider capabilities before using
a model in a new environment.

```json
{
  "opus-medium": {
    "providerInstanceId": "claudeAgent",
    "model": "claude-opus-5-5",
    "options": { "effort": "medium" }
  },
  "opus-high": {
    "providerInstanceId": "claudeAgent",
    "model": "claude-opus-5-5",
    "options": { "effort": "high" }
  },
  "fable-medium": {
    "providerInstanceId": "claudeAgent",
    "model": "claude-fable-5-2",
    "options": { "effort": "medium" }
  },
  "fable-high": {
    "providerInstanceId": "claudeAgent",
    "model": "claude-fable-5-2",
    "options": { "effort": "high" }
  }
}
```

coordinator: opus-medium
feature, refactoring: opus-medium
bug-fix: opus-medium
perf-issue: opus-medium
hillclimb: opus-medium
judgment and prose: opus-medium
hardest tasks: opus-medium
risk decision and implementation: opus-medium
escalation: opus-medium
routine reviewer: fable-high
Fable-authored code reviewer: opus-medium
how explorer: opus-medium
how explainer: opus-medium
why investigators: opus-medium
why synthesizer: opus-medium
reflect tooling: opus-medium
reflect judgment: opus-medium
reflect divergent: fable-high
reflect synthesizer: opus-medium
arena runners: opus-medium, fable-high
arena cross-judge pool: fable-high, opus-medium
swarm workers: opus-medium
architect runners: opus-medium, fable-high
interrogate reviewers: opus-medium, fable-high

## Routing policy

Explicit user model restrictions and requested panels take precedence.
Role assignments guide delegation. They do not change an active session's
model. Use the coordinator preset when starting a new coordinator.

After tracing the affected code, record `risk: <changed invariant or none>`
in the task checkpoint. Recheck it against the final diff. Treat a change as
risky when it alters any of these guarantees:

- Actor ownership, concurrency, backpressure, or cancellation.
- Permission checks or secret handling.
- Database migrations, durable identity, or persisted lifecycle transitions.
- Cross-provider execution or session lifecycle.
- Native OS packaging, process launch, or terminal independence.

Changing labels, padding, or presentation in one of these files is not
risky. For example, cron display wording stays routine when schedule
execution is unchanged. Message steering is risky when it changes
cancellation or pending-secret withdrawal, even if requested as a UI fix.

For a risky change, the owner decides it explicitly and records the
invariant, alternatives, evidence, and acceptance checks in the checkpoint
before writing the code. Escalate a concrete disagreement between agents
that source evidence cannot settle to a fresh Opus medium agent with that
compact brief. Also escalate after two failed focused fix or verification
attempts with root-cause evidence. An unavailable test platform is a
verification gap, not a reason to repeat the task.

Do not replay the whole transcript or add routine tracing, prose, cosmetic
review, or a final pass to every task. Use Opus high only on an explicit
user request.

## Delegation policy

For routine work, the active owner traces, implements, and verifies the
change. Use one independent reviewer for correctness and comments. Fable high
reviews Opus-authored work, and Opus medium reviews Fable-authored work.
Fable and Opus are the same model family, so independence also comes from
context: the reviewer is a fresh agent that did not write the code, gets the
diff and the brief rather than the author's reasoning, and is not told the
author's conclusions. The reviewer also checks the risk classification. Use
these reviewer roles for pre-merge verification. Preserve required native
and platform checks.

Automatic architect or arena work requires a substantive unresolved choice
about state, ownership, interfaces, or behavior. Crossing a function boundary,
touching several files, or choosing error wording does not suffice. Reuse
grounding already gathered. Keep simple how exploration and synthesis with
the active owner. Combine comment review with correctness review. Preserve
explicitly requested design variants, panels, and specialist checks.

The coordinator records the actual presets, risk classification, rework
rounds, and verification results in each task checkpoint.

## Runtime targets

Within T3, use its delegation tools when a child needs explicit options the
native tool cannot express. Follow the session's orchestration instructions
for native agents and background work. Preset names must never be passed as
`model`, and provider options belong in `target.options`.

Outside T3, native Claude agents use `model: opus` or `model: fable` with
the preset's `effort` when their tool schema supports those values. If the
runtime cannot express a preset, report the unavailable preset. Do not silently substitute a
different model or effort.
