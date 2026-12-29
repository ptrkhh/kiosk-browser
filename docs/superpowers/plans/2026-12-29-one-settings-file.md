# One settings file

**Goal:** everything that can be set is in `kiosk.ini`, once, on Windows, Linux and Android.

**Why:** the owner asked for one file instead of two (`kiosk.ini` and `kiosk-config.json`) and for
similar simplifications. Nothing is released yet, so names can still change.

## The file

- One `name = value` per line. `;` or `#` at the start of a line or after a space starts a comment.
  Quotes around a value are allowed. An empty value means the default.
- A `[heading]` groups lines for the reader and has no other meaning, so no setting can be under the
  wrong heading. Every name exists once.
- Lists are separated by spaces or commas.
- Only `url` is required. `{device_id}` in it becomes the device's name.
- A wrong value, a line that is not `name = value` or a name that is there twice shows the safe page,
  which names every problem. The other settings still count there: the device's name, the staff exit
  and the logs. No message contains a `pin_hash`.
- An unknown name is a warning in the log, as before.
- A `kiosk-config.json` in the folder is an error that says to move its settings: ignoring it would
  open the site under rules that nobody asked for.

## What goes away

| Before | Now |
|---|---|
| `[bootstrap] url` and `content.url` | `url` |
| `[exit_gesture]` and `input.exit_gesture` | `pin_hash`, `exit_taps`, `exit_corner` |
| `credential = NAME` | a file called `kiosk-credential.json` in the folder is used, like the videos |
| `region` for the logs | the logs use `site` |
| `revision`, `version` | nothing; they were for online settings |
| `allow_insecure_credential_permissions` | nothing; it was never documented and only made a key less safe |
| `logging.spool_reserve_high_mb` | fixed: 10 MB of `log_max_mb` are kept for warnings and errors |
| `level`, `url_detail`, `spool_max_mb` | `log_level`, `log_url_detail`, `log_max_mb` |
| the `rust-ini` library | about 40 lines of our own |

## Tasks

1. `kiosk-core`: `config::parse(text) -> Parsed { settings, errors, warnings }`; delete `bootstrap.rs`
   and `ConfigManager`; the key by its file name; fewer labels in the logs.
2. `kiosk-runtime`, `kiosk-main`, `kiosk-launcher`, `kiosk-android`: use it. The launcher uses the
   file's log settings too.
3. Template, packages, setup scripts, QR page and all tests: one file.
4. Guides: one table in the README, a short note for kiosks with the old two files.

## Review focus

- Old files: a `kiosk.ini` from before (with `[bootstrap] url`) opens the site; an old
  `kiosk-config.json` never gets ignored silently.
- Files from Windows: byte order mark, CRLF, tabs, quotes.
- Values with `=`, `#` or `;` inside: the PIN hash, addresses with `#/`.
- A wrong value must not reach the app through the safe page's settings.
- No PIN hash in a message, on the screen or in a log.
