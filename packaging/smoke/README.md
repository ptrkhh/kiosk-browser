# Linux smoke tests

Scenarios 1–12 and 16 run the released programs in weston, without a screen, on Ubuntu 24.04 and
26.04 for every pull request. `run-smoke.sh` has the scenarios; the ignored tests in
`crates/kiosk-smoke` call it one by one.

There is no touch screen, mouse or keyboard here, so the pages click their own links and buttons.
Everything that needs a real start-up, screen or input runs in a virtual PC instead:
[`test-vm.py`](../linux/test-vm.py) does the start at boot, touch, the on-screen keyboard, right
click, the PIN pad, the staff shortcut and exit, a crashed app, a hung page, both videos and the
package itself. Scenarios 13, 14, 15 and 17 used to do parts of that.

## Run it

```bash
cargo build --release -p kiosk-main -p kiosk-launcher
cargo build --release -p kiosk-main --example clear_probe
cargo build --release -p kiosk-smoke --bin fixture-httpd
SMOKE_TEST="$(cargo test --release -p kiosk-smoke --no-run --message-format=json |
  jq -r 'select(.target.name == "smoke_linux") | .executable // empty')"
KIOSK_SMOKE_I_MEAN_IT=1 KIOSK_BIN=target/release/kiosk-main \
  KIOSK_HTTPD_BIN=target/release/fixture-httpd \
  KIOSK_SMOKE_DRIVER="$PWD/packaging/smoke/run-smoke.sh" \
  "$SMOKE_TEST" --ignored --exact scenario_1_boot_and_fullscreen
```

It deletes `/var/lib/kiosk` between scenarios, which is why it wants `KIOSK_SMOKE_I_MEAN_IT=1`.

## What each scenario proves

| # | Proves | Mechanism |
|---|---|---|
| 1 | Boot → splash → remote home commits, window reaches fullscreen | boots against `fixtures/config.json`; the fixture httpd's access log is the "the browser really fetched this" oracle, `config.applied{revision:1}` in the spool is the "kiosk-config.json was used" oracle |
| 2 | Off-allowlist main-frame nav is blocked exactly once; target=_blank semantics | `fixtures/home.html` drives itself (see "Why the pages drive themselves") |
| 3 | Offline fallback: a failed reload falls to the bundled offline page | stops the fixture httpd, the page's own `location.reload()` hits a closed port |
| 4 | Renderer crash → `webview.crash` spooled, recovery navigates home | `pkill -f WebKitWebProcess` against the real subprocess (confirmed via `ps` before writing this: `/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1/WebKitWebProcess`) |
| 5 | Iframe main-frame-scope pin: an off-allowlist iframe is blocked with no leak into the top-level FSM | `fixtures/iframe-host.html`, loaded directly as `content.url` via `fixtures/config-iframe.json` |
| 6 | Profile clear completion: the privacy gate receives exactly one completion event | `kiosk-main --example clear_probe` uses the production `clear::clear` callback |
| 7 | A broken `kiosk.ini` or `kiosk-config.json` shows the safe page and never opens the site | `fixtures/kiosk-malformed.ini`, then a `kiosk-config.json` cut off after `{` |
| 8 | Native egress filter and the filter-degrade path | `hardening.html` drives off-list image/CSS/fetch/beacon/service-worker requests; the regular-file filter variant must emit `config.error` |
| 9 | Attachment downloads are cancelled before persistence | `download.html` reaches the attachment response, while the spool records `nav.blocked{reason:download}` and `/var/lib/kiosk` stays clear |
| 10 | On-screen keyboard, print and beforeunload | `controls.html` drives itself |
| 11 | Permission default-deny and the camera setting | `permissions.html` records geolocation/camera outcomes in denied and capability-enabled boots |
| 12 | Bus-less keep-awake degradation is non-fatal | `systemd-inhibit` child failure becomes `config.warn{field:display.keep_awake}` |
| 16 | Idle expiry clears profile data once | `idle.html` sets a cookie, then observes it absent after the real clear completion |


## Fixtures

- `fixtures/home.html` — scenario 2/3's content: self-drives an off-allowlist
  click, a target=_blank-allowed attempt, and a target=_blank-blocked attempt
  (`?probe=reload` query switches it to scenario 3's self-reload instead).
- `fixtures/allowed-target.html`, `fixtures/iframe-allowed.html` — trivial
  in-allowlist landing pages.
- `fixtures/iframe-host.html` — scenario 5's content: one in-allowlist iframe,
  one off-allowlist iframe (`http://evil.test/...`, never served — the guard
  must cancel before any DNS attempt, which it does: no external network is
  ever touched).
- `fixtures/kiosk.ini` — the device settings of every scenario but the malformed one.
- `fixtures/config.json`, `fixtures/config-reload.json`, `fixtures/config-iframe.json`
  — three variants of `kiosk-config.json` that differ only in `content.url`.
  `stage_config` picks one for the next start; `stage_probe_config` makes one with `jq` for
  the other pages.
- `fixtures/kiosk-credential.json` — a syntactically well-formed but fake
  service-account JSON. `ServiceAccount::from_json` only checks the three
  fields are non-empty (no PEM validation at boot or at telemetry-build time —
  verified by reading `crates/kiosk-core/src/logging/auth.rs`); real RSA
  signing is only attempted at flush time, in the background, and fails
  harmlessly (this sandbox's outbound proxy may or may not even reach
  `oauth2.googleapis.com` — irrelevant either way, since every scenario
  assertion reads the on-disk spool, which `Logger::log` populates
  synchronously and independently of upload success).
- `fixtures/kiosk-offline.mp4` — not a real video: only the opening of the file is checked here.

## What the scenarios can and cannot show

- **Scenario 1** uses weston's normal shell. The kiosk shell makes every window full screen, so the
  check would pass without the app asking for it. It also uses Xwayland, only to measure the window.
- **Scenario 3** needs `inotify-tools`: opening the video file is the only sign from outside that the
  offline page is on the screen. Without the tool it says BLOCKED instead of passing.
- **BLOCKED** means that this machine cannot do the check. **KNOWN GAP** means that it was done, and
  the app does not do this. Neither fails the run, and both are in the scenario's last line.
- **Links that open a new window** need a real click, so scenario 2 cannot try them.

## Egress: three measured residuals (P2-B)

The P2-B design left one question open for runtime to answer and made one claim
about the degrade path. Both were measured on WebKitGTK 2.52.3; the answers are
recorded here because the spec asked for exactly that ("recorded in this spec
*before merge*, not discovered in the field").

**1. Host-scoped blocks are enforced but silent.** A resource the native content
filter blocks never reaches `resource-load-started`, so the observer that emits
`nav.blocked{egress}` (`egress.rs`, `connect_resource_load_started` →
`WebResource::connect_failed`) never runs for it. Measured by instrumenting both
callbacks: in the healthy arm the four off-list URLs never appear at all; with
the filter absent, all four appear and all four report. So that telemetry exists
only when enforcement is *absent* — the signal and the enforcement are mutually
exclusive.

Consequence for operators: **on a working Linux kiosk, blocked subresource egress
produces no telemetry.** Zero `nav.blocked{egress}` is the healthy reading, not
evidence that nothing was blocked. Scenario 8 therefore asserts enforcement from
outside the process (see below) and asserts the observer only in the degraded arm.

**2. The native content filter is the only egress block on Linux.** A CSP belt
used to be injected here too, and was removed: it ran as a document-start user
script before `<head>` existed, so its `<meta http-equiv>` policy never took
effect. Consequence for operators: `egress.filter_absent` in the log means
nothing is blocked at all — not a weaker block, none — so alert on it. And the
first page load can start before the filter is ready (residual 3 below), so a
boot-time subresource may leak once.

**3. The filter install races the first page load.** The content filter is
compiled and added asynchronously (`webkit_user_content_filter_store_save` and its
completion callback, then `add_filter`), while the webview is already navigating.
Measured: the boot-time off-list subresource is blocked on an idle host, leaked
3/3 under load, and was blocked on the GitHub runner — genuinely intermittent. So
**a kiosk's very first navigation has a window in which subresource egress is
unenforced.** Steady-state enforcement is unaffected.

Scenario 8 therefore checks the two separately: a *late* off-list request (fired
~3s after load, well clear of the window) is asserted and is deterministic, while
the boot-time one is reported as a KNOWN GAP when it leaks rather than asserted —
a flaky gate teaches people to ignore it.

**KNOWN GAP vs BLOCKED.** The harness distinguishes them deliberately. BLOCKED
means *this environment cannot exercise the check* — a statement about the runner
(no camera, no input devices, no `inotifywait`). KNOWN GAP means *we ran it and
the product does not do this* — a statement about the code, measured and accepted
as a tracked residual. Both are surfaced in the scenario's verdict line so neither
can be silently forgotten, and neither fails the build. Conflating them would let
a real gap hide behind an environment excuse.

**How enforcement is asserted instead.** Every other off-list URL in
`hardening.html` points at `evil.test`, which never resolves — its absence from
the access log proves nothing. `http://127.0.0.1:8099/off-list-probe` is
off-allowlist (the allowlist names host `localhost`) but *is* served, so its
absence is real evidence. The two arms falsify each other: with the filter on the
GET never lands, with the filter gone it does.
