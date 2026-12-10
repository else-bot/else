---
name: control-ui
description: Drive and inspect this Rust application's native desktop UI or its guest browser through existing local harnesses and runtime tools. Use for UI reproduction, screenshots, accessibility checks, and visual verification.
---

Read the [local runtime rules](../../rules/plugin-compatibility.md) and [model presets](../../rules/pstack-models.md) before following this workflow.

# Control UI

Verify behavior on the real surface the change affects. Reuse this repository's
harnesses and the current session's UI tools. Read the
[development guide](../../../CONTRIBUTING.md) for the app's launch and test setup.

## Setup

1. Identify the surface: the NSH desktop app (`apps/desktop`), service-backed flow, or guest browser.
2. Inspect existing test and demo scripts before choosing a driver.
3. Follow the session's desktop containment rules before launching an app,
   running GUI tests, taking screenshots, or sending input.
4. For native desktop work, use the documented isolated desktop harness:
   [the native desktop guide](../verify-else/native-desktop.md). Package the
   app with `scripts/package-desktop.sh`; the window class is `bot.else.desktop`.
   For browser work, follow the session's browser-tool rules and use the
   repository's existing browser controls when appropriate.
5. Confirm the app is healthy and the selected window or page is the intended one.

## Interaction loop

1. Capture a fresh screenshot or accessibility snapshot before acting.
2. Select a target using accessible roles, labels, or stable app markers.
   Use coordinates only with a fresh screenshot and known window geometry.
3. Perform one action, then capture the resulting state.
4. Verify the expected behavior and collect the relevant logs or native profile.
5. Keep test data disposable and save evidence outside the repository unless
   the project documents another location.
6. Stop processes and clean up temporary sessions when finished.

If no suitable driver exists, report the missing capability and the affected
verification gap. Do not add an unrelated application stack just to run a probe.

## Omabox command reference

On Linux, read the installed omabox skill, then use `scripts/dev.py run
--desktop-binary .else-dev/desktop-package/else.bot/elsebot` for an isolated API
and the packaged desktop (without `--desktop-binary` it starts only the API). Use `scripts/dev.py test` for Rust tests.
Keep the printed box name and window address for all input and screenshots.
Confirm installed syntax with `omabox help scroll` and `omabox help keys`.

```sh
omabox shot -b BOX --window WINDOW
omabox scroll -b BOX --window WINDOW --wait X Y DY [DX]
omabox keys -b BOX --window WINDOW --wait ctrl+shift+g
omabox keys -b BOX --window WINDOW --wait -t 'Category name'
omabox keys -b BOX --window WINDOW --wait Return
```

`scroll` takes the pointer coordinates first, then the vertical delta, then
the optional horizontal delta. A delta of 15 is one wheel notch. `keys`
takes options before the key sequence. Use `-t TEXT` for literal text and
`ctrl+KEY` for a chord. Inspect the focused field before typing. Exit 124
after `--wait` means input was sent but the screen did not settle in time.
Inspect the result before sending input again.
