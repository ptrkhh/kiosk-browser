//! Telemetry — Google Cloud Logging (spec §6).

pub mod auth;
pub mod client;
pub mod entry;
pub mod event;
pub mod ratelimit;
pub mod spool;
pub mod time;
pub mod transport;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::logging::auth::AuthError;
use crate::logging::client::{ClientError, GclClient};
use crate::logging::entry::{EntryContext, LogEntry};
use crate::logging::event::Event;
use crate::logging::ratelimit::{Admit, RateLimiter};
use crate::logging::spool::{Spool, SpoolError};
use crate::logging::time::TrustedClock;

/// Flush triggers (spec TEL-07): every 10 s or 100 entries, whichever first.
pub const FLUSH_INTERVAL: Duration = Duration::from_secs(10);
pub const FLUSH_ENTRIES: usize = 100;

/// The most entries one `entries:write` carries. Equal to the entry trigger, so a
/// steady stream flushes in one request.
pub const MAX_BATCH: usize = 100;

const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(300);

/// How many times an entry NAMED by a permanent per-entry rejection is retried
/// before it is quarantined off the spool. See [`Logger::flush`].
pub const MAX_REJECT_ATTEMPTS: u32 = 3;

/// Bounded evidence kept about quarantined entries, for the operator.
const MAX_REMEMBERED_QUARANTINES: usize = 32;

/// The Logger's durable side-state, inside the spool root.
const REJECT_STATE_FILE: &str = "reject.json";
const REJECT_STATE_TMP: &str = "reject.json.tmp";

/// The rate limiter's suppressed counts (TEL-09), inside the spool root.
/// Deliberately a DIFFERENT file from `reject.json` — see [`SuppressState`].
const SUPPRESS_STATE_FILE: &str = "suppress.json";
const SUPPRESS_STATE_TMP: &str = "suppress.json.tmp";

/// How hard a durable write tries — because "durable" is two different
/// guarantees against two different threats, and this subsystem needs both.
///
/// `fsync` is what makes a write survive a **power cut**. It is *not* what makes
/// it survive a **process death**: once `write()` and `rename()` have returned,
/// the new bytes are in the kernel's page cache and the directory entry points at
/// them, so the *next process* reads them back whether or not this one was
/// `SIGKILL`ed. The kernel outlives the process.
///
/// That distinction is the whole reason this enum exists. It lets the
/// once-per-flush paths buy power-cut durability, while the once-per-EVENT path
/// (a rate-limiter suppression — which by construction only ever happens during a
/// flood) buys only kill durability, which is the threat it actually faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Durability {
    /// write + atomic rename. Survives a `SIGKILL`; does not survive a power cut.
    /// Cheap enough (no fsync) to pay on every event.
    ProcessKill,
    /// write + fsync + atomic rename + fsync(dir). Survives a power cut. Costs
    /// two fsyncs, so it belongs only on paths that run once per flush.
    PowerCut,
}

/// Write `text` to `dir/name` via a temp file and an atomic rename, at the
/// requested durability. The rename is what makes a reader (this process or the
/// next one) see either the whole old file or the whole new one, never a torn mix.
///
/// Callers swallow the error: a failure here degrades the state to its in-memory
/// behavior, and it must never propagate into `log()`.
fn write_state(
    dir: &Path,
    name: &str,
    tmp_name: &str,
    text: &str,
    durability: Durability,
) -> std::io::Result<()> {
    let tmp = dir.join(tmp_name);
    let mut f = File::create(&tmp)?;
    f.write_all(text.as_bytes())?;
    if durability == Durability::PowerCut {
        f.sync_all()?;
    }
    // Close before renaming: Windows will not rename a file that is still open.
    drop(f);
    fs::rename(&tmp, dir.join(name))?;
    if durability == Durability::PowerCut {
        // Make the rename itself durable, not just the file's contents.
        let _ = File::open(dir).map(|f| f.sync_all());
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum LoggerError {
    #[error("spool failure: {0}")]
    Spool(#[from] SpoolError),
    #[error("write failure: {0}")]
    Client(#[from] ClientError),
}

/// Is this HTTP status a statement about the *entry* ("this will never be
/// accepted") or about the *server* ("try again later")?
///
/// 408 (request timeout) and 429 (rate limited) are 4xx but are explicitly
/// retryable; every 5xx is. Everything else in the 4xx range is a rejection of
/// the request's content, and re-sending the same bytes will get the same
/// answer forever. A 2xx that nevertheless carries per-entry errors (see
/// `client.rs`) also names entries the server refused to store: that is a
/// content verdict, not a capacity one.
fn status_is_permanent(status: u16) -> bool {
    !matches!(status, 408 | 429) && !(500..600).contains(&status)
}

/// A single quarantined entry: what we dropped, and why.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Quarantined {
    pub insert_id: String,
    pub status: u16,
    pub attempts: u32,
}

/// The Logger's durable side-state, next to the spool's own (`spool/reject.json`).
///
/// It is persisted for the same reason T4 persists `dropped_expired`: **the
/// device whose telemetry matters most is the one the watchdog is killing every
/// few seconds**, and an in-memory retry budget resets on every boot. A poison
/// entry would then never reach `MAX_REJECT_ATTEMPTS` (that takes ~3 flushes),
/// would be re-sent from the spool on every boot, and would wedge the drain
/// FOREVER — the exact failure this design exists to prevent, reached through the
/// back door of a restart loop. The loss counters are persisted for the mirror
/// reason: a quarantine followed by a kill before the next `health.sample` would
/// otherwise erase its own evidence.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct RejectState {
    /// insert_id -> how many times a PERMANENT per-entry rejection named it.
    #[serde(default)]
    attempts: BTreeMap<String, u32>,
    #[serde(default)]
    dropped_rejected: u64,
    #[serde(default)]
    quarantined: Vec<Quarantined>,
}

impl RejectState {
    fn load(dir: &Path) -> RejectState {
        fs::read_to_string(dir.join(REJECT_STATE_FILE))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Write-then-rename, fsynced — the same durability recipe as the spool's
    /// `seq`. A failure is swallowed: it degrades this to the old in-memory
    /// behavior, and it must never propagate into `log()`.
    ///
    /// Always [`Durability::PowerCut`]: this is the retry budget that stops a
    /// poison entry wedging telemetry across a watchdog restart loop, and it is
    /// only ever written on the flush path (once per flush, never per event), so
    /// it can afford the two fsyncs and must not go without them.
    fn persist(&self, dir: &Path) {
        let Ok(text) = serde_json::to_string(self) else {
            return;
        };
        let _ = write_state(
            dir,
            REJECT_STATE_FILE,
            REJECT_STATE_TMP,
            &text,
            Durability::PowerCut,
        );
    }
}

/// The rate limiter's suppressed-event counts (TEL-09), made durable.
///
/// ## Why it is durable at all
///
/// This was the last loss counter in the subsystem living only in RAM
/// (`dropped_expired`, `dropped_rejected` and `quarantined` are all persisted next
/// to the fsynced spool, each with a test pinning it), and it had the same shape
/// of bug as the two already fixed: a `nav.blocked` redirect loop suppresses 40k
/// events, the watchdog kills the process before the next `tick()` can coalesce
/// them, and the summary entry — *the entire point of rate-limiting rather than
/// silently dropping* — is never emitted. The loss went silent at exactly the
/// moment it mattered.
///
/// ## Why it is a SEPARATE file from `reject.json`
///
/// Because the two have opposite cost profiles and opposite loss tolerances, and
/// sharing a file would force the strictest setting of each onto the other:
///
/// * `reject.json` is loss-INTOLERANT (losing the retry budget re-opens the
///   wedged-telemetry hole) and written once per flush, so it always fsyncs.
/// * this counter is written once per *suppressed event* — i.e. only ever during
///   a flood, at flood rate — and is loss-tolerant at the margin (a summary that
///   says 39 990 instead of 40 000 still says "redirect loop").
///
/// Folding the counter into `reject.json` and then writing it *without* fsync (to
/// afford the frequency) would drag the retry budget down to the counter's
/// durability; writing it *with* fsync (to protect the budget) would drag the
/// counter up to the budget's cost — see below. Two files, two answers.
///
/// ## Why the per-event write does NOT fsync
///
/// A suppression, by construction, only happens when something is flooding. It is
/// therefore the highest-frequency path in the whole logger — and the rate limiter
/// exists precisely to make a flood *cheap*. Paying two fsyncs per suppressed
/// event would make the suppressed path more expensive than the *admitted* one (an
/// INFO append fsyncs nothing at all — `spool.rs::enforce_budget` is explicit that
/// "an INFO append must not pay for an fsync it does not need"), and would turn a
/// 1 000/s redirect loop into 2 000 fsyncs/s of blocking I/O and flash wear on a
/// kiosk's eMMC. The mechanism that bounds the cost of a flood would have become
/// the thing that melts the device during one.
///
/// So the per-event write is [`Durability::ProcessKill`]: write + atomic rename,
/// no fsync. That is *exactly* the guarantee the finding calls for — the named
/// threat is a **watchdog `SIGKILL`**, and the page cache outlives the process, so
/// the next boot reads the count back in full. The counts are additionally fsynced
/// ([`Durability::PowerCut`]) whenever they are drained into a summary, once per
/// tick, which bounds what a genuine *power cut* can cost to the suppressions of a
/// single tick window.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct SuppressState {
    /// event name -> events suppressed but not yet coalesced into a summary entry.
    #[serde(default)]
    counts: BTreeMap<String, u64>,
}

impl SuppressState {
    fn load(dir: &Path) -> SuppressState {
        fs::read_to_string(dir.join(SUPPRESS_STATE_FILE))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn persist(&self, dir: &Path, durability: Durability) {
        let Ok(text) = serde_json::to_string(self) else {
            return;
        };
        let _ = write_state(
            dir,
            SUPPRESS_STATE_FILE,
            SUPPRESS_STATE_TMP,
            &text,
            durability,
        );
    }
}

/// The telemetry facade: rate-limit → stamp → spool → batch → drain (spec §6).
///
/// The **spool is the buffer**. `log()` writes every entry through to the spool
/// (fsynced there and then for WARNING+, TEL-10) and only counts how many are
/// pending; `flush()` drains the spool and hands the batch to the client, and
/// entries are removed *only* after Cloud Logging confirmed the write. There is
/// deliberately no in-memory batch that a `SIGKILL` could take with it.
///
/// `Send`, not `Sync`: it is designed to be *owned* by a dedicated thread
/// (TEL-10 — independent of the frequently-hung webview thread). It does not
/// spawn that thread.
pub struct Logger {
    ctx: EntryContext,
    spool: Spool,
    /// `None` without a Google key: the spool then is the log, and its size limit applies.
    client: Option<GclClient>,
    limiter: RateLimiter,
    clock: TrustedClock,
    /// `token.error` is logged once, not at every retry.
    key_refused: bool,

    /// Entries known to be awaiting delivery — see [`Logger::pending`].
    pending: usize,
    last_flush: Instant,

    /// Set after a failed flush; no flush is attempted before it elapses.
    backoff: Duration,
    retry_after: Option<Instant>,

    /// Durable: survives the SIGKILL that a crash loop delivers. See [`RejectState`].
    state: RejectState,

    /// Durable for the same reason, at a cheaper durability because it is written
    /// once per suppressed event rather than once per flush. See [`SuppressState`].
    suppressed: SuppressState,
}

impl Logger {
    pub fn new(
        ctx: EntryContext,
        spool: Spool,
        client: Option<GclClient>,
        limiter: RateLimiter,
        clock: TrustedClock,
    ) -> Logger {
        let state = RejectState::load(spool.dir());
        // A flood the last process did not live long enough to coalesce is still
        // owed a summary entry; the first `tick()` will emit it.
        let suppressed = SuppressState::load(spool.dir());
        // Whatever a previous process left spooled is still awaiting delivery, so
        // the entry trigger must see ALL of it.
        //
        // This used to be `drain_batch(MAX_BATCH)`, which caps at 100: a device
        // that crashed with a 40 MB spool reopened believing it had 100 entries to
        // deliver, the first flush drained exactly those 100 and set `pending` to
        // 0, and the entry trigger disarmed — so the backlog trickled out at one
        // batch per 10 s tick while the ring kept evicting entries that would never
        // be sent. `uncommitted_count` is an O(spool) scan, but it happens once, at
        // boot, alongside the seq self-heal that already reads every line.
        let pending = spool.uncommitted_count();
        Logger {
            ctx,
            spool,
            client,
            limiter,
            clock,
            key_refused: false,
            pending,
            last_flush: Instant::now(),
            backoff: BACKOFF_MIN,
            retry_after: None,
            state,
            suppressed,
        }
    }

    /// Record an event. **Infallible from the caller's perspective**: telemetry
    /// must never take down the kiosk, so every failure below (a full disk, a
    /// read-only spool directory, a serialization error) is swallowed here — it
    /// is the one place in the codebase where swallowing is the correct answer,
    /// because the alternative is a `?` in the caller's hot path that turns a
    /// logging problem into a kiosk outage.
    ///
    /// A WARNING-or-above entry is on disk and fsynced *before this returns*
    /// (TEL-10): a watchdog `SIGKILL` runs neither the panic hook nor `Drop`,
    /// so the `watchdog.safe_mode` line explaining why a device died has to be
    /// durable by the time the caller gets control back.
    pub fn log(&mut self, event: Event, fields: Map<String, Value>) {
        if matches!(self.limiter.admit(event), Admit::Suppress) {
            // The suppressed count is recorded DURABLY, not just in the limiter's
            // RAM (see `SuppressState`): the flood that trips the limiter is very
            // often the same flood that ends in a watchdog kill, and a count that
            // dies with the process takes the coalesced summary entry — the whole
            // point of rate-limiting rather than silently dropping — with it.
            //
            // `ProcessKill`, NOT `PowerCut`: this runs once per suppressed event,
            // i.e. at flood rate, and fsyncing here would make the mechanism that
            // exists to bound the cost of a flood into the most expensive path in
            // the logger. A `SIGKILL` is the threat named, and a write+rename
            // already beats it — the page cache outlives the process.
            *self
                .suppressed
                .counts
                .entry(event.name().to_string())
                .or_insert(0) += 1;
            self.suppressed
                .persist(self.spool.dir(), Durability::ProcessKill);
            return;
        }
        self.emit(event, fields);
    }

    /// Build, spool and count one entry, bypassing the rate limiter. Used by
    /// `log()` (post-admission) and by the coalesced summaries, which must never
    /// themselves be suppressed — a summary that got rate-limited away would
    /// hide the very flood it exists to report.
    fn emit(&mut self, event: Event, fields: Map<String, Value>) {
        let Ok(seq) = self.spool.next_seq() else {
            // The counter could not be reserved. Emitting anyway would risk
            // reusing an insertId, which makes Cloud Logging silently dedup a
            // real entry away — worse than dropping this one.
            return;
        };
        let entry = LogEntry::new(event, &self.ctx, seq, &self.clock, fields);
        if self.spool.append(&entry).is_err() {
            return;
        }
        self.pending += 1;
    }

    /// Drain the spool and write it to Cloud Logging.
    ///
    /// On success the batch is committed off the spool. On failure the entries
    /// stay spooled — with their `insertId`s intact, so the retry is byte-
    /// identical and Cloud Logging dedups whatever already landed (TEL-03) —
    /// and the next flush is delayed by an exponential backoff.
    ///
    /// ## Poison entries (the reason this is not a two-line function)
    ///
    /// Cloud Logging can reject *individual* entries: an oversized payload, a
    /// malformed field. Such an entry is rejected identically forever. The naive
    /// handler — "any error, keep the whole batch, retry" — therefore wedges the
    /// drain on the oldest poison entry and the device stops sending telemetry
    /// entirely, which looks exactly like a quiet, healthy device. That silent,
    /// permanent telemetry death is the worst failure mode in this module.
    ///
    /// So a `PartialFailure` is triaged, never blindly retried:
    ///
    /// * **The status decides transient vs permanent** (`status_is_permanent`).
    ///   A 429/5xx names entries the server had no *capacity* for; nothing is
    ///   wrong with them, so the whole batch is kept and retried, and no entry
    ///   is charged an attempt. Only a permanent status (a 4xx that is not
    ///   408/429, or the "impossible" 2xx-with-per-entry-errors) is a verdict on
    ///   the entries themselves.
    /// * **The entries NOT named were accepted.** They are committed off the
    ///   spool immediately — otherwise a poison entry would drag its innocent
    ///   batch-mates into an infinite retry with it.
    /// * **A named entry is charged an attempt, not dropped on the spot.**
    ///   Retrying it costs one request and could still succeed (Google's
    ///   per-entry codes are not reliably classifiable, and we may have been
    ///   handed a status that misdescribes the entry). After
    ///   `MAX_REJECT_ATTEMPTS` distinct rejections it is quarantined: committed
    ///   off the spool so the drain moves on.
    /// * **A quarantine is never silent.** It increments `dropped_rejected()`
    ///   and is recorded in `quarantined()`. This mirrors the spec's own idiom
    ///   for local loss (`spool.dropped_expired`, "surfaced in the next
    ///   `health.sample` — loss is visible, not silent"); P1-D reports both
    ///   counters from the same place.
    /// * **An UNATTRIBUTABLE permanent failure commits nothing.** If
    ///   `failed_indices` is empty, or names only indices outside the batch, we
    ///   have been told the batch failed but not *which* entries — and "not named
    ///   ⇒ accepted" would then quietly commit the ENTIRE batch off the spool for
    ///   entries Cloud Logging never stored. (Reachable, not theoretical: T7's
    ///   parser yields `Some(vec![])` for a `logEntryErrors: {}` body or for keys
    ///   that are not integers.) Silent loss of a whole batch is strictly worse
    ///   than a wedge, which is at least visible as a quiet device — so the whole
    ///   batch is kept, nothing is charged, and we back off.
    /// * The retry budget and the loss counters are **persisted** — see
    ///   [`RejectState`]; a crash loop must not reset them.
    pub fn flush(&mut self) -> Result<(), LoggerError> {
        let Some(client) = self.client.as_mut() else {
            return Ok(());
        };
        let batch = match self.spool.drain_batch(MAX_BATCH) {
            Ok(b) => b,
            Err(e) => {
                // A broken spool is a failure like any other: back off rather
                // than re-entering on every tick.
                self.last_flush = Instant::now();
                self.fail();
                return Err(e.into());
            }
        };
        self.last_flush = Instant::now();
        self.pending = self.pending.saturating_sub(batch.len());
        if batch.is_empty() {
            self.succeed();
            return Ok(());
        }

        match client.write(&batch) {
            Ok(()) => {
                self.spool.commit_drained(&batch)?;
                let mut changed = false;
                for e in &batch {
                    changed |= self.state.attempts.remove(&e.insert_id).is_some();
                }
                if changed {
                    self.state.persist(self.spool.dir());
                }
                self.succeed();
                Ok(())
            }
            Err(ClientError::PartialFailure {
                status,
                failed_indices,
                body,
            }) => {
                // Nothing was delivered, so these entries are still awaiting it.
                self.pending += batch.len();
                let attributable =
                    status_is_permanent(status) && failed_indices.iter().any(|i| *i < batch.len());
                if attributable {
                    self.triage_rejections(&batch, &failed_indices, status)?;
                }
                self.fail();
                Err(LoggerError::Client(ClientError::PartialFailure {
                    status,
                    failed_indices,
                    body,
                }))
            }
            Err(e) => {
                // Nothing is committed: the entries stay spooled with the same
                // insertIds and are retried after the backoff.
                self.pending += batch.len();
                self.fail();
                self.report_refused_key(&e);
                Err(e.into())
            }
        }
    }

    fn report_refused_key(&mut self, e: &ClientError) {
        let refused = match e {
            ClientError::Unauthorized | ClientError::Http { status: 403, .. } => true,
            // No answer, or none with the time in it: that is the network, not the key.
            ClientError::Auth(e) => {
                !matches!(e, AuthError::Transport(_) | AuthError::NoTrustedTime)
            }
            _ => false,
        };
        if refused && !self.key_refused {
            self.key_refused = true;
            let mut fields = Map::new();
            fields.insert("error".into(), Value::from(e.to_string()));
            self.emit(Event::TokenError, fields);
        }
    }

    /// The permanent-rejection half of `flush`'s triage. See its docs.
    ///
    /// The caller has already established that at least one `failed_indices`
    /// entry is IN RANGE, so "not named ⇒ accepted" is a sound inference here and
    /// nowhere else. Out-of-range indices are ignored (they name no entry we can
    /// charge), never wrapped or clamped onto an innocent entry.
    fn triage_rejections(
        &mut self,
        batch: &[LogEntry],
        failed_indices: &[usize],
        status: u16,
    ) -> Result<(), SpoolError> {
        let mut accepted: Vec<LogEntry> = Vec::new();
        let mut quarantine: Vec<LogEntry> = Vec::new();

        for (i, entry) in batch.iter().enumerate() {
            if !failed_indices.contains(&i) {
                // Cloud Logging stored it. Committing it is not merely safe, it
                // is required: leaving it behind would retry it forever
                // alongside the poison entry.
                accepted.push(entry.clone());
                self.state.attempts.remove(&entry.insert_id);
                continue;
            }
            let attempts = self
                .state
                .attempts
                .entry(entry.insert_id.clone())
                .or_insert(0);
            *attempts += 1;
            if *attempts >= MAX_REJECT_ATTEMPTS {
                let attempts = *attempts;
                self.state.attempts.remove(&entry.insert_id);
                self.state.dropped_rejected += 1;
                if self.state.quarantined.len() < MAX_REMEMBERED_QUARANTINES {
                    self.state.quarantined.push(Quarantined {
                        insert_id: entry.insert_id.clone(),
                        status,
                        attempts,
                    });
                }
                quarantine.push(entry.clone());
            }
        }

        // The budget and the counters must be durable BEFORE the entries leave
        // the spool: a kill in between must not lose the evidence of the drop.
        self.state.persist(self.spool.dir());

        // One commit call for the accepted and the quarantined together.
        //
        // `commit_drained` does NOT mean "remove these". Each ring advances a
        // leading committed PREFIX (see `Ring::commit`), so it means "advance the
        // longest acked prefix of these". When a poison entry physically PRECEDES
        // its accepted batch-mates in the SAME ring — three `AppStart`s with the
        // oldest rejected — the prefix cannot move past it and NOTHING is
        // committed. The mates are then re-drained and re-sent on every flush until
        // the poison is quarantined.
        //
        // That is bounded (MAX_REJECT_ATTEMPTS) and safe (the re-send reuses the
        // same insertIds, which Cloud Logging dedups), so we accept it rather than
        // rewriting segments in place — a crash mid-rewrite loses data, which is
        // strictly worse than a bounded re-send.
        //
        // What we must NOT do is decrement `pending` by `accepted.len()` on the
        // strength of a commit that did not happen: that under-counts undelivered
        // work and disarms the 100-entry trigger. So we decrement by what the spool
        // says it ACTUALLY committed.
        accepted.extend(quarantine);
        if !accepted.is_empty() {
            let committed = self.spool.commit_drained(&accepted)?;
            self.pending = self.pending.saturating_sub(committed);
        }
        Ok(())
    }

    /// Called on a timer by the owning thread. Flushes when 10 s have elapsed OR
    /// 100 entries are pending (spec TEL-07), and emits any coalesced rate-limit
    /// summaries first so a throttled loop stays visible in the very batch its
    /// suppression produced.
    pub fn tick(&mut self) {
        self.emit_summaries();

        if let Some(retry_after) = self.retry_after {
            if Instant::now() < retry_after {
                return;
            }
        }
        let due = self.pending >= FLUSH_ENTRIES || self.last_flush.elapsed() >= FLUSH_INTERVAL;
        if due {
            // `tick` is on the same "telemetry cannot kill the kiosk" footing as
            // `log`. The error is already recorded as a backoff.
            let _ = self.flush();
        }
    }

    /// Turn each suppressed-event count into a real entry (TEL-09), so the loop
    /// is bounded but never hidden.
    ///
    /// The counts are drained from the DURABLE state ([`SuppressState`]), not from
    /// the limiter's in-memory counters — so a flood that a watchdog kill
    /// interrupted still surfaces its summary on the next boot, instead of
    /// vanishing with the process it helped kill. The limiter's own counters are
    /// drained too, and DISCARDED: they count the same suppressions the durable
    /// state already has, and leaving them would double-count on the next call.
    fn emit_summaries(&mut self) {
        let _ = self.limiter.take_summaries();
        if self.suppressed.counts.is_empty() {
            return;
        }
        let drained = std::mem::take(&mut self.suppressed.counts);

        for (name, count) in &drained {
            // Only a capped event can ever have been suppressed, so `caps()` is a
            // total lookup for anything that got in here.
            let Some((event, _, _)) = ratelimit::caps().iter().find(|(e, _, _)| e.name() == name)
            else {
                continue;
            };
            let mut fields = Map::new();
            fields.insert("suppressed_count".into(), Value::from(*count));
            fields.insert("rate_limited".into(), Value::Bool(true));
            self.emit(*event, fields);
        }

        // Clear the durable counts only AFTER the summaries are spooled — never
        // before. Every capped event is WARNING+ (`nav.blocked`/`nav.error` are
        // WARNING, `webview.crash` is ERROR), so each `emit` above fsynced its
        // summary into the high ring before it returned (TEL-10): the evidence is
        // already on disk by the time we erase the counter that produced it.
        //
        // The ordering is the whole point. A crash in the window between emitting
        // and clearing re-emits a duplicate summary on the next boot — LOUD, and
        // harmless. Clearing first would instead have LOST the flood's evidence in
        // that window, which is precisely the failure this mechanism exists to
        // prevent. When the two failure modes are "say it twice" and "never say
        // it", a telemetry system picks the former, exactly as the spool itself
        // does (at-least-once delivery, deduped downstream by `insertId`).
        self.suppressed
            .persist(self.spool.dir(), Durability::PowerCut);
    }

    fn succeed(&mut self) {
        self.key_refused = false;
        self.backoff = BACKOFF_MIN;
        self.retry_after = None;
    }

    fn fail(&mut self) {
        self.retry_after = Some(Instant::now() + self.backoff);
        self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
    }

    /// Entries Cloud Logging permanently refused and we therefore dropped, so the
    /// rest of the telemetry could flow. Loss is visible, never silent: P1-D
    /// surfaces this in `health.sample` next to `spool.dropped_expired`.
    /// Durable across a restart: a quarantine followed by a watchdog kill before
    /// the next `health.sample` must not erase its own evidence.
    pub fn dropped_rejected(&self) -> u64 {
        self.state.dropped_rejected
    }

    /// A bounded record of which entries were quarantined and why. Also durable.
    pub fn quarantined(&self) -> &[Quarantined] {
        &self.state.quarantined
    }

    /// The device's clock is wrong. Each entry's `device_ts_raw` shows what it says.
    pub fn clock_skewed(&self) -> bool {
        self.clock.is_skewed()
    }

    /// Entries lost to the spool's drop-oldest budget (TEL-07).
    pub fn dropped_expired(&self) -> u64 {
        self.spool.dropped_expired()
    }

    /// **Entries awaiting delivery** — not "entries appended since the last
    /// flush". It counts everything logged (including whatever a previous process
    /// left spooled) and is reduced only by what a flush actually got *committed*;
    /// a failed flush puts its batch straight back. So after a flush that drained
    /// 100 of a 250-entry backlog it reads 150, the 100-entry trigger stays armed,
    /// and the backlog drains at one batch per tick instead of one per 10 s.
    ///
    /// On a fresh `Logger` it is the EXACT size of the backlog a previous process
    /// left spooled — every uncommitted line in both rings, not a `MAX_BATCH`-
    /// capped sample of it. That is what keeps the 100-entry trigger armed while a
    /// large backlog drains, at one batch per tick rather than one per 10 s.
    ///
    /// Two known imprecisions, both bounded and both in the safe direction for the
    /// trigger:
    /// * a `drain_batch` that itself failed leaves the count untouched (a lower
    ///   bound on that path);
    /// * an entry evicted by the spool's drop-oldest budget before it was ever
    ///   delivered is still counted here until the next `Logger::new` recounts. It
    ///   is reported as lost through `dropped_expired()`; the only consequence of
    ///   the over-count is that the entry trigger stays armed slightly too eagerly,
    ///   which costs one empty flush.
    pub fn pending(&self) -> usize {
        self.pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::UrlDetail;
    use crate::logging::auth::{ServiceAccount, TokenSource};
    use crate::logging::client::ENTRIES_WRITE_URL;
    use crate::logging::event::Severity;
    use crate::logging::spool::SpoolConfig;
    use crate::logging::transport::{HttpResponse, Transport, TransportError};
    use std::collections::VecDeque;
    use std::sync::{Arc, LazyLock, Mutex};

    static TEST_KEY_PEM: LazyLock<String> = LazyLock::new(|| {
        use rsa::pkcs8::{EncodePrivateKey, LineEnding};
        use rsa::RsaPrivateKey;
        let mut rng = rand::thread_rng();
        RsaPrivateKey::new(&mut rng, 2048)
            .expect("generate test RSA key")
            .to_pkcs8_pem(LineEnding::LF)
            .expect("encode pem")
            .to_string()
    });

    const HTTP_DATE: &str = "Sun, 12 Jul 2026 08:30:00 GMT";

    struct FakeTransport {
        writes: Mutex<Vec<String>>,
        responses: Mutex<VecDeque<Result<HttpResponse, String>>>,
    }

    impl FakeTransport {
        fn new(responses: Vec<Result<HttpResponse, String>>) -> Arc<Self> {
            Arc::new(Self {
                writes: Mutex::new(Vec::new()),
                responses: Mutex::new(responses.into()),
            })
        }
        fn write_count(&self) -> usize {
            self.writes.lock().unwrap().len()
        }
        fn write_body(&self, n: usize) -> Value {
            serde_json::from_str(&self.writes.lock().unwrap()[n]).unwrap()
        }
        /// The insertIds of the Nth posted batch.
        fn insert_ids(&self, n: usize) -> Vec<String> {
            self.write_body(n)["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["insertId"].as_str().unwrap().to_string())
                .collect()
        }
    }

    impl Transport for FakeTransport {
        fn post(
            &self,
            url: &str,
            _headers: &[(&str, &str)],
            body: &str,
        ) -> Result<HttpResponse, TransportError> {
            if url == ENTRIES_WRITE_URL {
                self.writes.lock().unwrap().push(body.to_string());
                let mut r = self.responses.lock().unwrap();
                let next = if r.len() > 1 {
                    r.pop_front().unwrap()
                } else {
                    r.front().expect("ran out of canned responses").clone()
                };
                return next.map_err(TransportError::Network);
            }
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: r#"{"access_token":"ya29.TEST","expires_in":3600}"#.into(),
            })
        }
    }

    fn ok(status: u16) -> Result<HttpResponse, String> {
        Ok(HttpResponse {
            status,
            headers: vec![],
            body: "{}".into(),
        })
    }

    fn resp(status: u16, body: &str) -> Result<HttpResponse, String> {
        Ok(HttpResponse {
            status,
            headers: vec![],
            body: body.into(),
        })
    }

    /// A `WriteLogEntriesPartialErrors` body naming `indices`.
    fn partial_body(indices: &[usize]) -> String {
        let mut errors = Map::new();
        for i in indices {
            errors.insert(
                i.to_string(),
                serde_json::json!({"code": 3, "message": "Log entry too large"}),
            );
        }
        serde_json::json!({
            "error": {
                "code": 400,
                "status": "INVALID_ARGUMENT",
                "details": [{
                    "@type": "type.googleapis.com/google.logging.v2.WriteLogEntriesPartialErrors",
                    "logEntryErrors": errors
                }]
            }
        })
        .to_string()
    }

    fn ctx() -> EntryContext {
        EntryContext {
            project_id: "proj".into(),
            device_id: "lobby-01".into(),
            site: "hq".into(),
            region: "asia-southeast1".into(),
            app_version: "0.1.0".into(),
            config_revision: Some(1),
            url_detail: UrlDetail::Path,
        }
    }

    fn clock() -> TrustedClock {
        let c = TrustedClock::new();
        c.observe_http_date(HTTP_DATE).unwrap();
        c
    }

    fn sa() -> ServiceAccount {
        ServiceAccount::from_json(
            &serde_json::json!({
                "private_key": *TEST_KEY_PEM,
                "client_email": "kiosk-logger@test-project.iam.gserviceaccount.com",
                "token_uri": "https://oauth2.googleapis.com/token",
            })
            .to_string(),
        )
        .unwrap()
    }

    fn spool_at(dir: &std::path::Path) -> Spool {
        Spool::open(
            dir,
            SpoolConfig {
                max_mb: 50,
                reserve_high_mb: 10,
                segment_mb: 5,
            },
        )
        .expect("spool opens")
    }

    fn logger_with(dir: &std::path::Path, t: Arc<FakeTransport>) -> Logger {
        let c = clock();
        let client = GclClient::new(TokenSource::new(sa(), t.clone(), c.clone()), t, c.clone());
        let limiter = RateLimiter::new(c.clone());
        Logger::new(ctx(), spool_at(dir), Some(client), limiter, c)
    }

    fn logger_without_a_key(dir: &std::path::Path, max_mb: u64) -> Logger {
        let config = SpoolConfig {
            max_mb,
            reserve_high_mb: 1,
            segment_mb: 1,
        };
        let spool = Spool::open(dir, config).unwrap();
        let c = clock();
        Logger::new(ctx(), spool, None, RateLimiter::new(c.clone()), c)
    }

    #[test]
    fn without_a_client_entries_stay_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = logger_without_a_key(dir.path(), 5);
        l.log(Event::AppStart, Map::new());
        l.log(Event::NetOffline, Map::new());
        l.flush().expect("no key is not a failure");
        assert_eq!(l.pending(), 2);
        assert_eq!(spooled_lines(dir.path()).len(), 2);
    }

    #[test]
    fn without_a_client_the_spool_stays_under_its_limit() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = logger_without_a_key(dir.path(), 3);
        let mut fields = Map::new();
        fields.insert("text".into(), Value::from("x".repeat(64 * 1024)));
        for _ in 0..100 {
            l.log(Event::AppStart, fields.clone()); // 6.4 MB in all
            l.tick();
        }
        let size: u64 = ["high", "low"]
            .iter()
            .flat_map(|ring| std::fs::read_dir(dir.path().join("spool").join(ring)).unwrap())
            .map(|f| f.unwrap().metadata().unwrap().len())
            .sum();
        assert!(size <= 3 * 1024 * 1024, "{size} bytes on disk");
        assert!(l.dropped_expired() > 0, "the oldest entries make room");
    }

    /// The operator sees in the log file why nothing arrives, once and not at every retry.
    #[test]
    fn a_refused_key_is_logged_once_until_it_works_again() {
        // 401 is tried again at once with a new token. 403: the key may not write logs.
        for (status, answers) in [(401, 4), (403, 2)] {
            refused_key(status, answers);
        }
    }

    fn refused_key(status: u16, answers: usize) {
        let dir = tempfile::tempdir().unwrap();
        let mut responses: Vec<_> = (0..answers).map(|_| resp(status, "{}")).collect();
        responses.push(ok(200));
        let t = FakeTransport::new(responses);
        let mut l = logger_with(dir.path(), t.clone());
        l.log(Event::AppStart, Map::new());
        let token_errors = |dir: &std::path::Path| {
            let is_one = |e: &&Value| e["jsonPayload"]["event"] == "token.error";
            spooled_lines(dir).iter().filter(is_one).count()
        };
        for _ in 0..2 {
            assert!(l.flush().is_err());
            assert_eq!(token_errors(dir.path()), 1);
        }
        l.flush().unwrap();
    }

    /// Every JSONL line under the spool root, of any ring.
    fn spooled_lines(dir: &std::path::Path) -> Vec<Value> {
        let mut out = Vec::new();
        for ring in ["high", "low"] {
            let d = dir.join("spool").join(ring);
            let Ok(rd) = std::fs::read_dir(&d) else {
                continue;
            };
            let mut names: Vec<_> = rd
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".jsonl"))
                .collect();
            names.sort();
            for n in names {
                let text = std::fs::read_to_string(d.join(n)).unwrap();
                for line in text.lines().filter(|l| !l.trim().is_empty()) {
                    out.push(serde_json::from_str(line).unwrap());
                }
            }
        }
        out
    }

    /// What a fresh `Spool` over the same directory would still re-deliver, i.e.
    /// the uncommitted entries. NOT the same as `spooled_lines`: `commit_drained`
    /// advances a persisted cursor rather than rewriting segments, so a committed
    /// entry is still physically present in its file.
    fn uncommitted(dir: &std::path::Path) -> Vec<String> {
        spool_at(dir)
            .drain_batch(1000)
            .unwrap()
            .iter()
            .map(|e| e.insert_id.clone())
            .collect()
    }

    /// TEL-10. A watchdog SIGKILL runs neither the panic hook nor `Drop`, so the
    /// entry explaining why the device died has to be durable *by the time `log`
    /// returns* — not at the next flush, not at shutdown. This test reads the
    /// spool files straight off disk, with no cooperation from the `Logger` (no
    /// flush, no drop): what it asserts is exactly what a `kill -9` would leave.
    #[test]
    fn a_high_severity_event_is_on_disk_before_log_returns() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![ok(200)]);
        let mut lg = logger_with(dir.path(), t.clone());

        lg.log(Event::WatchdogSafeMode, Map::new());

        let lines = spooled_lines(dir.path());
        assert_eq!(lines.len(), 1, "the entry must already be on disk");
        assert_eq!(lines[0]["jsonPayload"]["event"], "watchdog.safe_mode");
        assert_eq!(lines[0]["severity"], "CRITICAL");
        assert_eq!(
            t.write_count(),
            0,
            "and it must be durable WITHOUT the network having been touched"
        );
        // It must be in the PROTECTED (high) ring, or an INFO flood could evict it.
        let high = dir.path().join("spool").join("high");
        let bytes: u64 = std::fs::read_dir(&high)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".jsonl"))
            .map(|e| e.metadata().unwrap().len())
            .sum();
        assert!(bytes > 0, "a CRITICAL entry belongs in the protected ring");
    }

    #[test]
    fn flush_writes_the_spooled_entries_and_commits_them() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![ok(200)]);
        let mut lg = logger_with(dir.path(), t.clone());

        lg.log(Event::AppStart, Map::new());
        lg.log(Event::NetOffline, Map::new());
        lg.flush().expect("200");

        assert_eq!(t.write_count(), 1);
        let ids = t.insert_ids(0);
        assert_eq!(ids.len(), 2, "both entries posted, got {ids:?}");

        // Committed: a second flush has nothing left to send.
        lg.flush().expect("nothing left");
        assert_eq!(
            t.write_count(),
            1,
            "a committed batch must not be sent again"
        );
        // And the same is true across a reopen — the commit is on disk.
        let mut re = spool_at(dir.path());
        assert!(
            re.drain_batch(100).unwrap().is_empty(),
            "the commit must be durable, not just in memory"
        );
    }

    #[test]
    fn a_failed_flush_keeps_the_entries_spooled_for_retry() {
        let dir = tempfile::tempdir().unwrap();
        // 500 first, then 200: the retry succeeds.
        let t = FakeTransport::new(vec![resp(500, "backend unavailable"), ok(200)]);
        let mut lg = logger_with(dir.path(), t.clone());

        lg.log(Event::AppStart, Map::new());
        lg.log(Event::WatchdogHang, Map::new());
        lg.flush().expect_err("500");

        let first = t.insert_ids(0);
        assert_eq!(first.len(), 2);

        // Nothing was committed away.
        assert_eq!(
            uncommitted(dir.path()).len(),
            2,
            "a failed flush must not lose entries"
        );

        lg.flush().expect("the retry succeeds");
        let second = t.insert_ids(1);
        assert_eq!(
            second, first,
            "the retry MUST reuse the same insertIds byte-identically — that is \
             the only thing that makes at-least-once delivery effectively-once \
             (TEL-03)"
        );
        // Both must be real, distinct ids, or the equality above is vacuous.
        assert_eq!(first[0], "lobby-01-1");
        assert_eq!(first[1], "lobby-01-2");
    }

    #[test]
    fn a_flush_fires_after_100_entries() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![ok(200)]);
        let mut lg = logger_with(dir.path(), t.clone());

        for _ in 0..99 {
            lg.log(Event::AppStart, Map::new());
            lg.tick();
        }
        assert_eq!(
            t.write_count(),
            0,
            "99 entries and well under 10 s: nothing should have flushed yet"
        );

        lg.log(Event::AppStart, Map::new());
        lg.tick();
        assert_eq!(
            t.write_count(),
            1,
            "the 100th entry must trigger a flush (TEL-07)"
        );
        assert_eq!(t.insert_ids(0).len(), 100);
    }

    /// `log()` is called from the kiosk's hot paths. A logging failure must never
    /// become a kiosk failure — so a spool that cannot be written to (here: its
    /// directory is replaced by a FILE, so every create/append underneath it
    /// fails with ENOTDIR) must not panic and must not propagate.
    #[test]
    fn logging_never_panics_even_when_the_spool_is_broken() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![ok(200)]);
        let mut lg = logger_with(dir.path(), t.clone());

        // Detonate the spool underneath the live Logger.
        std::fs::remove_dir_all(dir.path().join("spool")).unwrap();
        std::fs::write(dir.path().join("spool"), b"not a directory").unwrap();

        // Both tiers, and both entry paths.
        lg.log(Event::AppStart, Map::new());
        lg.log(Event::WatchdogSafeMode, Map::new());
        lg.tick(); // must not panic either
                   // A flush over a broken spool is an Err, never a panic.
        let _ = lg.flush();
    }

    #[test]
    fn rate_limited_events_produce_a_coalesced_summary_entry_on_tick() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![ok(200)]);
        let mut lg = logger_with(dir.path(), t.clone());

        // nav.blocked: burst 20 (TEL-09), then one more every 6 s. On a slow disk this loop can
        // take that long, so a few more than 20 may get through.
        for _ in 0..60 {
            lg.log(Event::NavBlocked, Map::new());
        }
        let logged = lg.pending();
        assert!(
            (20..30).contains(&logged),
            "the cap must actually have bitten, but {logged} got through"
        );

        lg.tick();
        lg.flush().unwrap();

        let sent = t.write_body(0);
        let entries = sent["entries"].as_array().unwrap();
        let summary = entries
            .iter()
            .find(|e| e["jsonPayload"]["suppressed_count"].is_number())
            .expect("a suppressed flood must surface as a coalesced summary entry");
        assert_eq!(summary["jsonPayload"]["event"], "nav.blocked");
        assert_eq!(summary["jsonPayload"]["suppressed_count"], 60 - logged);
        assert_eq!(
            entries.len(),
            logged + 1,
            "the admitted ones + exactly ONE coalesced summary"
        );
        // The summary is a real entry: severity and insertId like any other.
        assert_eq!(summary["severity"], "WARNING");
        assert!(summary["insertId"]
            .as_str()
            .unwrap()
            .starts_with("lobby-01-"));
    }

    #[test]
    fn an_end_to_end_pass_reaches_the_transport() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![ok(200)]);
        let mut lg = logger_with(dir.path(), t.clone());

        let mut fields = Map::new();
        fields.insert("exit_code".into(), Value::from(86));
        lg.log(Event::WatchdogRestart, fields);

        // The 10 s timer has not elapsed, so force the flush the way the owning
        // thread's timer eventually would.
        lg.flush().expect("200");

        assert_eq!(t.write_count(), 1, "the request must have reached the wire");
        let body = t.write_body(0);
        assert_eq!(body["partialSuccess"], Value::Bool(true));
        let e = &body["entries"].as_array().unwrap()[0];
        assert_eq!(e["jsonPayload"]["event"], "watchdog.restart");
        assert_eq!(e["jsonPayload"]["exit_code"], 86);
        assert_eq!(e["logName"], "projects/proj/logs/kiosk");
        assert_eq!(e["resource"]["labels"]["node_id"], "lobby-01");
        assert_eq!(e["insertId"], "lobby-01-1");
    }

    // --- The poison entry (see `Logger::flush`) ---

    /// THE failure this task exists to prevent: Cloud Logging permanently rejects
    /// ONE entry, and the naive "keep the batch, retry" handler then retries the
    /// same batch forever. The device goes permanently, silently quiet.
    ///
    /// After a bounded number of attempts the poison entry must be quarantined so
    /// the healthy entries behind it can flow again.
    #[test]
    fn a_permanently_rejected_entry_is_quarantined_and_stops_wedging_the_drain() {
        let dir = tempfile::tempdir().unwrap();
        // Entry index 0 (the oldest) is poison: rejected 400 every single time.
        // Then, once it is gone, a plain 200.
        let t = FakeTransport::new(vec![
            resp(400, &partial_body(&[0])),
            resp(400, &partial_body(&[0])),
            resp(400, &partial_body(&[0])),
            ok(200),
        ]);
        let mut lg = logger_with(dir.path(), t.clone());

        lg.log(Event::AppStart, Map::new()); // lobby-01-1: the poison entry
        lg.log(Event::NetOffline, Map::new()); // lobby-01-2: innocent, WARNING

        for _ in 0..MAX_REJECT_ATTEMPTS {
            let _ = lg.flush();
        }

        assert_eq!(
            lg.dropped_rejected(),
            1,
            "the poison entry must eventually be dropped, or telemetry is dead \
             forever"
        );
        assert_eq!(lg.quarantined().len(), 1);
        assert_eq!(lg.quarantined()[0].insert_id, "lobby-01-1");
        assert_eq!(lg.quarantined()[0].status, 400);
        assert_eq!(lg.quarantined()[0].attempts, MAX_REJECT_ATTEMPTS);

        // The drain is unwedged: nothing is left to re-deliver, and a fresh entry
        // flies.
        assert!(
            uncommitted(dir.path()).is_empty(),
            "the poison entry (and its accepted batch-mate) must be off the spool"
        );
        lg.log(Event::AppStop, Map::new());
        lg.flush().expect("telemetry flows again");
        assert!(t.insert_ids(3).contains(&"lobby-01-3".to_string()));
    }

    /// The other half: a poison entry must NOT drag its innocent batch-mates into
    /// the retry with it. Cloud Logging ACCEPTED them (they are not in
    /// `failed_indices`); re-sending them forever is pure waste, and if the
    /// poison never cleared they would be stuck behind it.
    #[test]
    fn the_entries_a_partial_failure_accepted_are_committed_not_retried() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![
            resp(400, &partial_body(&[1])), // only the SECOND entry is bad
            ok(200),
        ]);
        let mut lg = logger_with(dir.path(), t.clone());

        lg.log(Event::AppStart, Map::new()); // -1 accepted
        lg.log(Event::NetOffline, Map::new()); // -2 REJECTED
        lg.log(Event::AppStop, Map::new()); // -3 accepted
        let _ = lg.flush();

        assert_eq!(
            uncommitted(dir.path()),
            vec!["lobby-01-2".to_string()],
            "only the REJECTED entry may stay spooled; the accepted ones were \
             stored by Cloud Logging and must be committed"
        );

        let _ = lg.flush();
        assert_eq!(
            t.insert_ids(1),
            vec!["lobby-01-2".to_string()],
            "the retry must carry ONLY the rejected entry"
        );
    }

    /// The case the two tests above CANNOT see. In both of them the poison entry
    /// lands in a different RING from its batch-mates (INFO vs WARNING), so no
    /// ring ever holds a non-acked line ahead of an acked one — and
    /// `Ring::commit` advances a leading committed PREFIX. Here all three entries
    /// are `AppStart` (INFO → the same ring) and the OLDEST is the poison, so the
    /// prefix cannot advance past it: the accepted mates stay physically spooled
    /// until the poison is quarantined.
    ///
    /// That is bounded and safe (the re-send reuses the same insertIds, which
    /// Cloud Logging dedups). What must NOT happen is `pending` being decremented
    /// for entries that were never committed off the spool: that under-counts
    /// undelivered work and disarms the 100-entry trigger.
    #[test]
    fn a_poison_entry_ahead_of_its_accepted_mates_in_the_same_ring_keeps_pending_honest() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![
            resp(400, &partial_body(&[0])),
            resp(400, &partial_body(&[0])),
            resp(400, &partial_body(&[0])),
            ok(200),
        ]);
        let mut lg = logger_with(dir.path(), t.clone());

        // All INFO => all in the LOW ring, in this physical order.
        lg.log(Event::AppStart, Map::new()); // -1: poison, and the OLDEST line
        lg.log(Event::AppStart, Map::new()); // -2: accepted
        lg.log(Event::AppStart, Map::new()); // -3: accepted
        assert_eq!(lg.pending(), 3);

        let _ = lg.flush(); // attempt 1: -1 rejected, -2/-3 "accepted"

        // The prefix cannot advance past the poison line, so nothing left the
        // spool — and `pending` must say so.
        assert_eq!(
            uncommitted(dir.path()),
            vec![
                "lobby-01-1".to_string(),
                "lobby-01-2".to_string(),
                "lobby-01-3".to_string()
            ],
            "a leading poison line blocks the whole ring's commit prefix"
        );
        assert_eq!(
            lg.pending(),
            3,
            "pending must count what is ACTUALLY still spooled: decrementing by \
             accepted.len() here under-counts undelivered work and disarms the \
             100-entry trigger"
        );

        // Once the poison is quarantined the prefix clears in one go.
        let _ = lg.flush();
        let _ = lg.flush();
        assert_eq!(lg.dropped_rejected(), 1);
        assert!(
            uncommitted(dir.path()).is_empty(),
            "quarantining the head unblocks the prefix for its mates"
        );
        assert_eq!(lg.pending(), 0, "and pending must land back at zero");
    }

    /// A transient rejection must NOT be treated as poison. A 429/5xx says the
    /// server had no capacity, not that the entry is bad — dropping it after N
    /// attempts would throw away perfectly good telemetry during an outage,
    /// which is exactly when telemetry matters.
    #[test]
    fn a_transiently_rejected_entry_is_never_quarantined() {
        for status in [429u16, 500, 503] {
            let dir = tempfile::tempdir().unwrap();
            let t = FakeTransport::new(vec![resp(status, &partial_body(&[0]))]);
            let mut lg = logger_with(dir.path(), t.clone());

            lg.log(Event::AppStart, Map::new());
            for _ in 0..(MAX_REJECT_ATTEMPTS * 3) {
                let _ = lg.flush();
            }

            assert_eq!(
                lg.dropped_rejected(),
                0,
                "HTTP {status} is a capacity verdict, not a content verdict: the \
                 entry must be kept and retried forever, not quarantined"
            );
            assert_eq!(
                uncommitted(dir.path()),
                vec!["lobby-01-1".to_string()],
                "HTTP {status}: the entry must still be spooled for retry"
            );
        }
    }

    /// Quarantining is a last resort, not a first response: a rejection that
    /// clears on retry must not have cost the entry anything.
    #[test]
    fn a_rejection_that_later_succeeds_is_not_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![resp(400, &partial_body(&[0])), ok(200)]);
        let mut lg = logger_with(dir.path(), t.clone());

        lg.log(Event::AppStart, Map::new());
        let _ = lg.flush(); // attempt 1: rejected, kept
        assert_eq!(uncommitted(dir.path()), vec!["lobby-01-1".to_string()]);
        assert_eq!(lg.dropped_rejected(), 0, "one rejection is not a verdict");

        lg.flush().expect("the second attempt succeeds");
        assert_eq!(lg.dropped_rejected(), 0);
        assert_eq!(t.insert_ids(1), vec!["lobby-01-1".to_string()]);
    }

    /// The batch-loss hole. `partial_error_indices` (T7) builds its vec from the
    /// `logEntryErrors` keys, so an empty `logEntryErrors: {}` — or keys that are
    /// not integers — yields a `PartialFailure` with an EMPTY index set. The
    /// "not named ⇒ Cloud Logging accepted it" inference then applies to the whole
    /// batch and commits every entry off the spool, permanently, for entries that
    /// were never stored. Silent loss of an entire batch, no counter touched.
    ///
    /// An unattributable failure means we know the batch failed but not which
    /// entries. Nothing may be committed and nothing may be charged.
    #[test]
    fn an_unattributable_partial_failure_commits_nothing() {
        let unattributable = [
            // logEntryErrors: {} — the parser returns Some(vec![]).
            serde_json::json!({"error":{"code":400,"status":"INVALID_ARGUMENT","details":[{
                "@type":"type.googleapis.com/google.logging.v2.WriteLogEntriesPartialErrors",
                "logEntryErrors": {}
            }]}})
            .to_string(),
            // Indices that name no entry in a batch of 2.
            partial_body(&[7, 9]),
        ];

        for body in unattributable {
            let dir = tempfile::tempdir().unwrap();
            let t = FakeTransport::new(vec![resp(400, &body)]);
            let mut lg = logger_with(dir.path(), t.clone());

            lg.log(Event::AppStart, Map::new());
            lg.log(Event::NetOffline, Map::new());
            for _ in 0..(MAX_REJECT_ATTEMPTS * 2) {
                let _ = lg.flush();
            }

            assert_eq!(
                uncommitted(dir.path()),
                vec!["lobby-01-1".to_string(), "lobby-01-2".to_string()],
                "a permanent failure that names no entry in the batch must commit \
                 NOTHING — the entries were not stored, and committing them is \
                 unrecoverable silent loss of the whole batch. Body: {body}"
            );
            assert_eq!(
                lg.dropped_rejected(),
                0,
                "and nothing may be charged an attempt either"
            );
            assert!(lg.quarantined().is_empty());
        }
    }

    /// An out-of-range index alongside a real one must not derail the triage: the
    /// in-range entry is still charged, the bogus index is simply ignored.
    #[test]
    fn an_out_of_range_index_alongside_a_real_one_is_ignored_not_wrapped() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![resp(400, &partial_body(&[1, 42]))]);
        let mut lg = logger_with(dir.path(), t.clone());

        lg.log(Event::AppStart, Map::new()); // -1: accepted
        lg.log(Event::NetOffline, Map::new()); // -2: rejected
        let _ = lg.flush();

        assert_eq!(
            uncommitted(dir.path()),
            vec!["lobby-01-2".to_string()],
            "index 42 names nothing and must not be wrapped onto an innocent entry"
        );
    }

    /// IMPORTANT-2. The device whose telemetry matters most is the one the
    /// watchdog is killing every few seconds. An in-memory retry budget resets on
    /// every boot, so the poison entry never reaches MAX_REJECT_ATTEMPTS (that
    /// takes ~3 flushes), is re-sent from the spool on every boot, and wedges the
    /// drain FOREVER — this design's own failure mode, through the back door of a
    /// restart loop.
    #[test]
    fn the_retry_budget_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();

        // Boot 1: two permanent rejections. Not yet at the limit.
        let t = FakeTransport::new(vec![resp(400, &partial_body(&[0]))]);
        let mut lg = logger_with(dir.path(), t.clone());
        lg.log(Event::AppStart, Map::new());
        let _ = lg.flush();
        let _ = lg.flush();
        assert_eq!(lg.dropped_rejected(), 0, "2 of 3 attempts: not yet dropped");
        drop(lg); // the watchdog's SIGKILL: no Drop hook does anything for us

        // Boot 2: ONE more rejection must be enough. If the budget reset, the
        // entry survives this flush and telemetry is wedged forever.
        let t = FakeTransport::new(vec![resp(400, &partial_body(&[0])), ok(200)]);
        let mut lg = logger_with(dir.path(), t.clone());
        let _ = lg.flush();

        assert_eq!(
            lg.dropped_rejected(),
            1,
            "the retry budget must be DURABLE: a crash loop resets an in-memory \
             counter on every boot, so the poison entry would never reach the \
             limit and would wedge the drain forever"
        );
        assert!(
            uncommitted(dir.path()).is_empty(),
            "and the drain must be unwedged"
        );
    }

    /// IMPORTANT-3. `dropped_rejected` is how the operator ever learns of the
    /// loss (P1-D surfaces it in `health.sample`, as T4 does for
    /// `spool.dropped_expired`). A quarantine followed by a kill before the next
    /// sample must not erase its own evidence.
    #[test]
    fn the_loss_counters_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![resp(400, &partial_body(&[0]))]);
        let mut lg = logger_with(dir.path(), t.clone());
        lg.log(Event::AppStart, Map::new());
        for _ in 0..MAX_REJECT_ATTEMPTS {
            let _ = lg.flush();
        }
        assert_eq!(lg.dropped_rejected(), 1);
        assert_eq!(lg.quarantined()[0].insert_id, "lobby-01-1");
        drop(lg);

        let t = FakeTransport::new(vec![ok(200)]);
        let lg = logger_with(dir.path(), t);
        assert_eq!(
            lg.dropped_rejected(),
            1,
            "loss is reported, not swallowed — a counter the crash resets makes \
             the loss silent exactly when it happened"
        );
        assert_eq!(lg.quarantined()[0].insert_id, "lobby-01-1");
        assert_eq!(lg.quarantined()[0].status, 400);
    }

    /// IMPORTANT-4. `pending()` means "awaiting delivery". A flush that drained
    /// 100 of a larger backlog must leave the rest counted, or the 100-entry
    /// trigger disarms and the backlog crawls out at one batch per 10 s.
    #[test]
    fn pending_counts_undelivered_entries_not_appends_since_the_last_flush() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![ok(200)]);
        let mut lg = logger_with(dir.path(), t.clone());

        for _ in 0..250 {
            lg.log(Event::AppStart, Map::new());
        }
        assert_eq!(lg.pending(), 250);

        lg.flush().unwrap();
        assert_eq!(
            lg.pending(),
            150,
            "a flush delivers at most MAX_BATCH; the remaining backlog is still \
             awaiting delivery and the entry trigger must stay armed"
        );
        lg.tick(); // still >= 100 pending => flushes again immediately
        assert_eq!(t.write_count(), 2);
        assert_eq!(lg.pending(), 50);

        // A failed flush puts its batch back: those entries are still undelivered.
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![resp(500, "boom")]);
        let mut lg = logger_with(dir.path(), t);
        lg.log(Event::AppStart, Map::new());
        let _ = lg.flush();
        assert_eq!(lg.pending(), 1, "a failed flush delivered nothing");
    }

    /// A spool left behind by a killed process is still awaiting delivery, so the
    /// new Logger must count it — otherwise a restart hides a full backlog from
    /// the entry trigger.
    #[test]
    fn a_reopened_logger_counts_the_backlog_a_previous_process_left() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![resp(500, "boom")]);
        let mut lg = logger_with(dir.path(), t);
        for _ in 0..3 {
            lg.log(Event::AppStart, Map::new());
        }
        let _ = lg.flush();
        drop(lg);

        let t = FakeTransport::new(vec![ok(200)]);
        let lg = logger_with(dir.path(), t);
        assert_eq!(lg.pending(), 3, "the orphaned spool is undelivered work");
    }

    /// IMPORTANT-4, the case the 3-entry pinning test above structurally cannot
    /// reach. `Logger::new` used to count the backlog with
    /// `drain_batch(MAX_BATCH)`, capped at 100 — so a device that crashed with a
    /// 40 MB spool reopened with `pending == 100`, the first flush drained exactly
    /// those 100 and set `pending` to 0, and the entry trigger DISARMED. The
    /// backlog then trickled out at one batch per 10 s tick while the ring kept
    /// evicting entries that would never be sent.
    #[test]
    fn a_reopened_logger_drains_a_backlog_larger_than_max_batch_one_batch_per_tick() {
        let dir = tempfile::tempdir().unwrap();

        // A previous process spooled 250 entries and died without delivering them.
        {
            let t = FakeTransport::new(vec![resp(500, "boom")]);
            let mut lg = logger_with(dir.path(), t);
            for _ in 0..250 {
                lg.log(Event::AppStart, Map::new());
            }
            let _ = lg.flush();
        }

        let t = FakeTransport::new(vec![ok(200)]);
        let mut lg = logger_with(dir.path(), t.clone());
        assert_eq!(
            lg.pending(),
            250,
            "the WHOLE orphaned backlog is undelivered work — capping the count at \
             MAX_BATCH disarms the entry trigger after the first flush"
        );

        // Each tick must drain a full batch, because the trigger stays armed.
        lg.tick();
        assert_eq!(t.write_count(), 1);
        assert_eq!(lg.pending(), 150);
        lg.tick();
        assert_eq!(
            t.write_count(),
            2,
            "still >= 100 pending: flush immediately"
        );
        assert_eq!(lg.pending(), 50);
        lg.tick(); // below the entry trigger now, but the 10 s timer has not run
        assert_eq!(
            t.write_count(),
            2,
            "under 100 pending and inside the interval: nothing more is due"
        );

        // And every one of the 250 really is accounted for.
        let sent: usize = (0..t.write_count()).map(|n| t.insert_ids(n).len()).sum();
        assert_eq!(sent, 200, "two full batches went out");
        assert_eq!(
            uncommitted(dir.path()).len(),
            50,
            "the remainder is spooled"
        );
    }

    /// IMPORTANT-5. The suppressed count was the LAST loss counter in this
    /// subsystem living only in RAM — `dropped_expired`, `dropped_rejected` and
    /// `quarantined` are all durable, each with a test pinning it. A `nav.blocked`
    /// redirect loop suppresses thousands of events; the watchdog kills the process
    /// before the next `tick()` coalesces them; and the summary entry — the entire
    /// point of rate-limiting rather than silently dropping — is never emitted. The
    /// loss goes silent at exactly the moment it mattered.
    #[test]
    fn the_suppressed_count_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();

        // The flood. nav.blocked: burst 20, plus a few more on a slow disk (see
        // `rate_limited_events_produce_a_coalesced_summary_entry_on_tick`).
        let logged = {
            let t = FakeTransport::new(vec![ok(200)]);
            let mut lg = logger_with(dir.path(), t.clone());
            for _ in 0..60 {
                lg.log(Event::NavBlocked, Map::new());
            }
            let logged = lg.pending();
            assert!(
                (20..30).contains(&logged),
                "the cap must actually have bitten, but {logged} got through"
            );
            // The watchdog SIGKILLs the device HERE — before any tick() could
            // coalesce the suppressions into a summary. No Drop hook saves us.
            assert_eq!(t.write_count(), 0);
            logged
        };

        // The flood wrote its count to the SIDECAR, and never touched the retry
        // budget. The separation is load-bearing: `suppress.json` is rewritten at
        // flood rate WITHOUT an fsync (a SIGKILL is the threat, and the page cache
        // beats it), whereas `reject.json` guards the poison-entry retry budget and
        // must always fsync. Sharing one file would force one of those two to take
        // the other's setting. See `SuppressState`.
        let spool_dir = dir.path().join("spool");
        assert!(
            spool_dir.join(SUPPRESS_STATE_FILE).exists(),
            "the suppressed count must be on disk before any tick(): {:?}",
            std::fs::read_dir(&spool_dir).unwrap().collect::<Vec<_>>()
        );
        assert!(
            !spool_dir.join(REJECT_STATE_FILE).exists(),
            "a rate-limit flood must not rewrite the retry-budget file at all"
        );

        // Next boot. The summary must still be emitted.
        let t = FakeTransport::new(vec![ok(200)]);
        let mut lg = logger_with(dir.path(), t.clone());
        lg.tick();
        lg.flush().unwrap();

        let entries = t.write_body(0)["entries"].as_array().unwrap().clone();
        let summary = entries
            .iter()
            .find(|e| e["jsonPayload"]["suppressed_count"].is_number())
            .expect(
                "a flood the watchdog interrupted must STILL surface its coalesced \
                 summary — a count that dies with the process makes the loss silent \
                 exactly when it mattered",
            );
        assert_eq!(summary["jsonPayload"]["event"], "nav.blocked");
        assert_eq!(
            summary["jsonPayload"]["suppressed_count"],
            60 - logged,
            "and the count must be the real one, not a restarted zero"
        );
        assert_eq!(summary["jsonPayload"]["rate_limited"], Value::Bool(true));

        // Drained, not repeated: a second boot must not re-emit it.
        drop(lg);
        let t2 = FakeTransport::new(vec![ok(200)]);
        let mut lg = logger_with(dir.path(), t2.clone());
        lg.log(Event::AppStop, Map::new()); // so there is a batch to inspect at all
        lg.tick();
        lg.flush().unwrap();
        let again = t2.write_body(0)["entries"].as_array().unwrap().clone();
        assert!(
            !again
                .iter()
                .any(|e| e["jsonPayload"]["suppressed_count"].is_number()),
            "the durable count is drained when it is coalesced, not re-emitted \
             forever: {again:?}"
        );
    }

    #[test]
    fn a_severity_is_routed_to_the_ring_its_severity_demands() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![ok(200)]);
        let mut lg = logger_with(dir.path(), t);
        lg.log(Event::AppStart, Map::new()); // INFO
        lg.log(Event::NetOffline, Map::new()); // WARNING

        let sev: Vec<Severity> = spooled_lines(dir.path())
            .iter()
            .map(|v| serde_json::from_value(v["severity"].clone()).unwrap())
            .collect();
        assert!(sev.contains(&Severity::Info));
        assert!(sev.contains(&Severity::Warning));
    }

    /// TEL-10: the Logger is owned by a dedicated thread, independent of the
    /// frequently-hung webview thread. If it stops being `Send`, that design is
    /// dead and this fails to compile.
    #[test]
    fn the_logger_is_send_so_a_dedicated_thread_can_own_it() {
        fn assert_send<T: Send>() {}
        assert_send::<Logger>();

        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![ok(200)]);
        let mut lg = logger_with(dir.path(), t.clone());
        std::thread::spawn(move || {
            lg.log(Event::AppStart, Map::new());
            lg.flush().unwrap();
        })
        .join()
        .unwrap();
        assert_eq!(t.write_count(), 1);
    }

    #[test]
    fn a_failed_flush_backs_off_instead_of_hammering_the_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let t = FakeTransport::new(vec![resp(500, "boom")]);
        let mut lg = logger_with(dir.path(), t.clone());

        for _ in 0..100 {
            lg.log(Event::AppStart, Map::new());
        }
        lg.tick(); // 100 entries => flush => 500 => backoff
        assert_eq!(t.write_count(), 1);

        for _ in 0..100 {
            lg.log(Event::AppStart, Map::new());
            lg.tick();
        }
        assert_eq!(
            t.write_count(),
            1,
            "inside the backoff window no further request may be made"
        );
    }
}
