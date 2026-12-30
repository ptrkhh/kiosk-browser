//! The app state machine types and transition function (spec §3.3, §3.5).
//!
//! [`Machine::on`] is the whole contract: feed it one [`Event`], it mutates the visible
//! [`AppState`] and returns the [`Effect`]s `kiosk-main` must execute. Pure and total —
//! every `(state, event)` pair has a defined outcome, and an unhandled pair is a
//! deliberate no-op (never a panic), because a locked kiosk must degrade, not crash, on a
//! stray event.
//!
//! # Carrying the home url (a deliberate design decision)
//!
//! The last-applied home url is held as [`Machine::home`], a single `Option<String>`
//! field on the machine — **not** threaded through the `Offline` / `Clearing`
//! state variants. Rules 3, 4 and 9 all re-navigate "home" after a detour
//! through Offline / idle-reset, and the named failure mode (spec/plan) is *a machine that
//! reaches `Offline` and then cannot re-navigate on reconnect — a stuck kiosk*. Centralising
//! the url in one field written in exactly one place ([`Machine::go_online`]) means every
//! path into a non-Online state retains it for free; threading it through each variant
//! would create N transitions that must each remember to copy it, and a single missed copy
//! *is* the stuck kiosk. `Online { url }` still carries its url because that url is the
//! identity of what is on screen — but it is always a clone of `home`, by construction.
//!
//! # Driver contract: `ConfigApplied` repeats
//!
//! `kiosk-main` sends `ConfigApplied` again every few minutes. That is what brings the site
//! back after a failed load while the network is fine. While `Online` the repeat does nothing,
//! and while `Clearing` it is ignored, because navigating then would break the privacy gate.

use crate::net::prober::Link;

/// The visible state of the kiosk (spec §3.3). Not persisted — see the module docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppState {
    /// Initial state, before any config has been resolved.
    Boot,
    /// Reading the settings.
    ConfigLoad,
    /// Showing the content site at `url`. `url` is always the current [`Machine::home`].
    Online { url: String },
    /// Showing the looping offline video: no network, or the site failed to load. Every
    /// repeated `ConfigApplied` tries the site again.
    Offline,
    /// A profile clear is in flight after an idle reset; the site stays hidden until
    /// [`Event::ProfileCleared`] arrives (spec §3.5).
    Clearing,
    /// Showing the screen saver: nobody has used the kiosk for a while.
    Screensaver,
    /// Entered only out-of-band via `kiosk-main --safe`; **no** `Event` transitions into it.
    Safe,
}

/// An input to the state machine. Emitted by `kiosk-main` from the prober, the webview,
/// the idle timer, the profile-clear callback, and the retry timer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Config loaded/applied; the effective home url to navigate to.
    ConfigApplied { url: String },
    /// The prober flipped (P1-C only fires this on a real, already-damped flip).
    LinkChanged(Link),
    /// The current target failed to load (DNS/TLS/HTTP) while the link is believed up.
    NavigationFailed,
    /// The native idle timer fired (Task 3, spec §3.5).
    IdleExpired,
    /// The async profile clear finished (Task 3, spec §3.5).
    ProfileCleared,
    /// Nobody has used the kiosk for `display.screensaver_seconds`. Repeats until somebody does,
    /// so the screen saver also comes back after a lost connection.
    ScreensaverDue,
    /// Somebody touched the screen saver.
    Touched,
    /// A page of the site is on the screen.
    SiteShown,
    /// The page's process ended, so the screen is empty.
    PageDied,
    /// It ended for the second time within a minute. The driver says so, it has a clock.
    PageDiedAgain,
    /// The process of a frame from another site ended: a hole in the page. The driver makes a
    /// [`Event::PageDied`] of it, but only once a minute.
    FrameDied,
}

/// A side effect for `kiosk-main` to execute. The FSM never acts (spec §4) — it only
/// returns these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Navigate the webview to this URL.
    Navigate(String),
    /// Display the offline video loop.
    ShowVideo,
    /// Display the screen saver's video.
    ShowScreensaver,
    /// Display the bundled boot splash.
    ShowSplash,
    /// Clear cookies/storage (and autofill/login stores if `full`).
    ClearProfile { full: bool },
}

/// The static configuration the machine needs to decide transitions. Built by `kiosk-main`
/// from the effective [`crate::config::schema::Content`].
#[derive(Debug, Clone)]
pub struct MachineConfig {
    /// `content.clear_data_on_reset` — whether idle reset clears the profile (Task 3).
    pub idle_clear: bool,
}

/// The app state machine. Pure: no I/O, no clock, no persistence (see the module docs).
#[derive(Debug)]
pub struct Machine {
    state: AppState,
    cfg: MachineConfig,
    /// The last-applied home url — the single source of truth for re-navigation after any
    /// detour through Offline / idle-reset. `None` until the first `ConfigApplied`.
    home: Option<String>,
    /// The profile clear of an idle reset, or of the start, has not run yet.
    /// Every path back to `home` runs it first.
    clear_owed: bool,
    /// The screen saver, not home, follows the profile clear that is running.
    saver_next: bool,
    /// The site is on the screen. While `Online` it may still be loading, or about to fail.
    site_shown: bool,
    /// What the prober said last.
    link: Link,
}

impl Machine {
    /// Build a machine in [`AppState::Boot`] with no home yet. A fresh process always
    /// starts here (there is no persisted state to restore — see the module docs).
    pub fn new(cfg: MachineConfig) -> Machine {
        Machine {
            state: AppState::Boot,
            home: None,
            // Nobody knows who used the kiosk before it started, or whether a reset was due.
            clear_owed: cfg.idle_clear,
            cfg,
            saver_next: false,
            site_shown: false,
            link: Link::Online,
        }
    }

    /// The current visible state.
    pub fn state(&self) -> &AppState {
        &self.state
    }

    /// The site was opened and nothing of it is on the screen yet.
    pub fn is_waiting(&self) -> bool {
        matches!(self.state, AppState::Online { .. }) && !self.site_shown
    }

    /// Feed one event; mutate the state and return the effects to execute.
    ///
    /// Every `(state, event)` pair not matched below is a deliberate no-op: a stray event on a
    /// locked kiosk must not crash.
    pub fn on(&mut self, event: Event) -> Vec<Effect> {
        use AppState::*;
        use Event::*;

        if let LinkChanged(link) = event {
            self.link = link;
        }
        match (&self.state, event) {
            // Rule 1 (+ its natural extensions): config resolved while we are NOT already
            // showing the site → navigate there. `Boot`/`ConfigLoad` are the first-config
            // paths; `Offline` is the recovery path: the retry timer re-sends `ConfigApplied`,
            // and without this arm one failed load would leave the kiosk
            // on the video for as long as the link stays up. (`Online + ConfigApplied` is the next
            // arm: it navigates only when the url actually changed.)
            (Boot | ConfigLoad | Offline, ConfigApplied { url }) => self.go_online(url),

            // The same url again (the retry timer) must NOT reload the live page; another url
            // navigates there. `home` is the current url by the `go_online` invariant.
            (Online { .. }, ConfigApplied { url }) => {
                if self.home.as_deref() == Some(url.as_str()) {
                    Vec::new()
                } else {
                    self.go_online(url)
                }
            }

            // Rule 3: the prober flips offline while showing the site → offline video.
            (Online { .. }, LinkChanged(Link::Offline)) => self.go_offline(),

            // Rule 4: the prober flips online while offline → re-navigate the remembered
            // home. `home` is always `Some` here (Offline is only reachable once config was
            // applied), but the machine stays total: no home → stay Offline and wait for the
            // next `ConfigApplied`, which recovers via the arm above.
            (Offline, LinkChanged(Link::Online)) => match self.home.clone() {
                Some(url) => self.go_online(url),
                None => Vec::new(),
            },

            // Rule 5: the site failed while the link is up → offline video.
            (Online { .. }, NavigationFailed) => self.go_offline(),

            // Rule 9 (idle reset, THE PRIVACY GATE, spec §3.5): the idle timer fired while
            // Online and clear_data_on_reset is set → clear the FULL profile and GATE re-display
            // behind `Clearing` until the async clear reports back via `ProfileCleared`. There is
            // NO `Navigate` home here. Emitting one now would display the
            // fresh home over un-cleared session data, the exact leak §3.5 exists to prevent; the
            // re-navigation is deferred to the `ProfileCleared` arm below.
            (Online { .. }, IdleExpired) if self.cfg.idle_clear => self.clear_first(),

            // Rule 9 (idle reset while the site is off screen): keep the video up, but owe
            // the clear. Dropping it would bring home back with the old login.
            (Offline, IdleExpired | ScreensaverDue) => {
                self.clear_owed = self.cfg.idle_clear;
                Vec::new()
            }

            // Rule 9 (idle reset, no-clear path): the idle timer fired while Online and
            // clear_data_on_reset is NOT set → just reload home fresh, no clear, no gating.
            (Online { .. }, IdleExpired) => match self.home.clone() {
                Some(url) => {
                    // An address with a `#` may only scroll: no new page, so no `SiteShown`.
                    let shown = self.site_shown && url.contains('#');
                    let effects = self.go_online(url);
                    self.site_shown = shown;
                    effects
                }
                None => Vec::new(),
            },

            (Online { .. }, SiteShown) => {
                self.site_shown = true;
                // The address of the connection check can be blocked where the site is not.
                self.link = Link::Online;
                Vec::new()
            }

            // A site that does not load must end in the offline video, not in "touch to start".
            (Online { .. } | Clearing, ScreensaverDue) if !self.site_shown => Vec::new(),
            // Screen saver: the visitor's data goes first, as in rule 9.
            (Online { .. }, ScreensaverDue) if self.cfg.idle_clear => {
                self.saver_next = true;
                self.clear_first()
            }
            (Online { .. }, ScreensaverDue) => self.show_screensaver(),
            (Clearing, ScreensaverDue) => {
                self.saver_next = true;
                Vec::new()
            }
            (Clearing, ProfileCleared) if self.saver_next && self.link == Link::Offline => {
                self.saver_next = false;
                self.go_offline()
            }
            (Clearing, ProfileCleared) if self.saver_next => self.show_screensaver(),
            // `Online`: somebody went back from the site to the screen saver's page.
            (Screensaver | Online { .. }, Touched | PageDied) => match self.home.clone() {
                Some(url) => self.go_online(url),
                None => Vec::new(),
            },
            (Offline, PageDied) => self.go_offline(),
            // Opening it at once would go on forever. The retry opens the site in a few minutes.
            (Screensaver | Online { .. }, PageDiedAgain) => self.go_offline(),
            (Screensaver, LinkChanged(Link::Offline)) => self.go_offline(),

            // Rule 9 (clear completed): show home NOW, over the freshly cleared profile. `home`
            // is always `Some` (it was on screen or about to be), but the machine stays total.
            (Clearing, ProfileCleared) => match self.home.clone() {
                Some(url) => self.go_online(url),
                None => Vec::new(),
            },

            // Rule 8: a LinkChanged to the link we are already in is a no-op
            // (the prober already damped it), and every other unmatched pair is a no-op for now.
            _ => Vec::new(),
        }
    }

    /// Remember `url` as home and transition to [`AppState::Online`], emitting the navigate.
    /// The single writer of `home` and the single entry into `Online`, so the invariant
    /// "`Online.url` is always the current `home`" holds by construction — that one source
    /// of truth is what lets rule 4 re-navigate home after any detour through Offline.
    /// An owed profile clear runs first and gates the navigate behind `Clearing`.
    fn go_online(&mut self, url: String) -> Vec<Effect> {
        self.home = Some(url.clone());
        self.site_shown = false;
        if self.clear_owed {
            return self.clear_first();
        }
        self.state = AppState::Online { url: url.clone() };
        vec![Effect::Navigate(url)]
    }

    /// Clear the profile; home follows on `ProfileCleared`. The splash goes first: a page
    /// still open during the clear could write its state back afterwards.
    fn clear_first(&mut self) -> Vec<Effect> {
        self.clear_owed = false;
        self.state = AppState::Clearing;
        vec![Effect::ShowSplash, Effect::ClearProfile { full: true }]
    }

    fn show_screensaver(&mut self) -> Vec<Effect> {
        self.saver_next = false;
        self.state = AppState::Screensaver;
        vec![Effect::ShowScreensaver]
    }

    /// Transition to [`AppState::Offline`], emitting the offline-video effect. `home` is
    /// left untouched — that is the whole point of holding it on the machine (rule 4).
    fn go_offline(&mut self) -> Vec<Effect> {
        self.state = AppState::Offline;
        vec![Effect::ShowVideo]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "https://home.example/kiosk";
    const HOME2: &str = "https://home.example/other";

    /// The splash goes up before the clear: a page still on screen can write its state back.
    const CLEAR: [Effect; 2] = [Effect::ShowSplash, Effect::ClearProfile { full: true }];

    fn cfg() -> MachineConfig {
        MachineConfig { idle_clear: true }
    }

    /// Same as [`cfg`] but with `idle_clear: false` — the no-clear idle-reset path (Task 3).
    fn cfg_no_clear() -> MachineConfig {
        MachineConfig { idle_clear: false }
    }

    /// A machine driven from cold boot to `Online { HOME }` (so `home` is remembered).
    fn online() -> Machine {
        let mut m = Machine::new(cfg());
        m.on(Event::ConfigApplied {
            url: HOME.to_string(),
        });
        assert_eq!(
            m.on(Event::ProfileCleared),
            vec![Effect::Navigate(HOME.to_string())],
            "premise: boot+ConfigApplied must navigate home"
        );
        assert_eq!(
            m.state(),
            &AppState::Online {
                url: HOME.to_string()
            },
            "premise: online after config applied"
        );
        m
    }

    // Rule 1: the first settings open the site.
    /// The last visitor may have left before a power cut, or a reset was due while offline.
    #[test]
    fn a_start_deletes_the_last_visitors_data_before_the_site_opens() {
        let mut m = Machine::new(cfg());
        let applied = Event::ConfigApplied {
            url: HOME.to_string(),
        };
        assert_eq!(m.on(applied), CLEAR);
        assert_eq!(m.state(), &AppState::Clearing);
        assert_eq!(
            m.on(Event::ProfileCleared),
            [Effect::Navigate(HOME.to_string())]
        );
    }

    #[test]
    fn a_start_keeps_the_data_if_the_owner_wants_that() {
        let mut m = Machine::new(cfg_no_clear());
        let applied = Event::ConfigApplied {
            url: HOME.to_string(),
        };
        assert_eq!(m.on(applied), [Effect::Navigate(HOME.to_string())]);
    }

    // Rule 3 — Online + LinkChanged(Offline) → Offline + ShowVideo.
    #[test]
    fn online_link_offline_shows_video_and_goes_offline() {
        let mut m = online();

        let fx = m.on(Event::LinkChanged(Link::Offline));

        assert_eq!(fx, vec![Effect::ShowVideo]);
        assert_eq!(m.state(), &AppState::Offline);
    }

    // Rule 4 — Offline + LinkChanged(Online) → re-navigate the remembered home. This is the
    // anti-stuck-kiosk test: a machine that reaches Offline must be able to navigate back.
    #[test]
    fn offline_link_online_renavigates_remembered_home() {
        let mut m = online();
        m.on(Event::LinkChanged(Link::Offline));
        assert_eq!(m.state(), &AppState::Offline, "premise: offline");

        let fx = m.on(Event::LinkChanged(Link::Online));

        assert_eq!(
            fx,
            vec![Effect::Navigate(HOME.to_string())],
            "reconnect MUST re-navigate the remembered home -- a machine that reaches \
             Offline and cannot navigate back is a stuck kiosk"
        );
        assert_eq!(
            m.state(),
            &AppState::Online {
                url: HOME.to_string()
            }
        );
    }

    // Rule 5 — Online + NavigationFailed → Offline + ShowVideo.
    #[test]
    fn online_nav_failed_shows_video_and_goes_offline() {
        let mut m = online();

        let fx = m.on(Event::NavigationFailed);

        assert_eq!(
            fx,
            vec![Effect::ShowVideo],
            "a site failure falls to the offline video"
        );
        assert_eq!(m.state(), &AppState::Offline);
    }

    // Rule 8 — a LinkChanged to the link we are already in is a no-op (damping is the
    // prober's job; the FSM adds no hysteresis). Two LinkChanged(Offline) must not double-fire.
    #[test]
    fn repeated_link_offline_is_a_noop_from_offline() {
        let mut m = online();
        let first = m.on(Event::LinkChanged(Link::Offline));
        assert_eq!(first, vec![Effect::ShowVideo], "the real flip fires once");
        assert_eq!(m.state(), &AppState::Offline);

        let second = m.on(Event::LinkChanged(Link::Offline));

        assert!(
            second.is_empty(),
            "a LinkChanged(Offline) while already Offline must NOT re-fire an effect -- the \
             FSM adds no hysteresis of its own"
        );
        assert_eq!(m.state(), &AppState::Offline);
    }

    // Rule 8 (mirror) — LinkChanged(Online) while already Online is a no-op.
    #[test]
    fn repeated_link_online_is_a_noop_from_online() {
        let mut m = online();

        let fx = m.on(Event::LinkChanged(Link::Online));

        assert!(
            fx.is_empty(),
            "a LinkChanged(Online) while already Online must be a no-op"
        );
        assert_eq!(
            m.state(),
            &AppState::Online {
                url: HOME.to_string()
            }
        );
    }

    // `home` is refreshed by a later ConfigApplied, so reconnect navigates the NEWEST home,
    // not the first one ever seen.
    #[test]
    fn reconnect_uses_the_latest_applied_home() {
        let mut m = online(); // home = HOME
        m.on(Event::LinkChanged(Link::Offline)); // -> Offline

        let fx = m.on(Event::ConfigApplied {
            url: HOME2.to_string(),
        }); // home = HOME2, online
        assert_eq!(fx, vec![Effect::Navigate(HOME2.to_string())]);

        m.on(Event::LinkChanged(Link::Offline)); // -> Offline
        let back = m.on(Event::LinkChanged(Link::Online));

        assert_eq!(
            back,
            vec![Effect::Navigate(HOME2.to_string())],
            "reconnect must navigate the MOST RECENT home, not the original"
        );
        assert_eq!(
            m.state(),
            &AppState::Online {
                url: HOME2.to_string()
            }
        );
    }

    // RT-04 / OD-6 — reload-avoidance: a config re-applied with the SAME url while Online
    // must NOT re-navigate (that is the every-300s-poll case). Goes RED against a table that
    // re-navigates on every ConfigApplied.
    #[test]
    fn online_config_applied_same_url_is_a_noop() {
        let mut m = online(); // Online { HOME }, home = HOME

        let fx = m.on(Event::ConfigApplied {
            url: HOME.to_string(),
        });

        assert!(
            fx.is_empty(),
            "the SAME url re-applied while Online must not reload the live page"
        );
        assert_eq!(
            m.state(),
            &AppState::Online {
                url: HOME.to_string()
            },
            "state unchanged when the url did not change"
        );
    }

    // RT-04 / OD-6 — the url-change gap: an applied config that CHANGES url while
    // Online must navigate to the new url and refresh home. Goes RED against HEAD's
    // always-ignore behaviour (deviation D2), which is the whole point of this fix.
    #[test]
    fn online_config_applied_changed_url_navigates() {
        let mut m = online(); // Online { HOME }, home = HOME

        let fx = m.on(Event::ConfigApplied {
            url: HOME2.to_string(),
        });

        assert_eq!(
            fx,
            vec![Effect::Navigate(HOME2.to_string())],
            "a changed url while Online must navigate to it (RT-04)"
        );
        assert_eq!(
            m.state(),
            &AppState::Online {
                url: HOME2.to_string()
            }
        );
    }

    // RT-04 — the changed url must also refresh `home`, so a later reconnect re-navigates
    // the NEW url, never the stale one. Goes RED against an impl that ignored the Online
    // ConfigApplied (home would stay stale and reconnect would navigate the old url).
    #[test]
    fn changed_url_while_online_refreshes_home_for_reconnect() {
        let mut m = online(); // Online { HOME }, home = HOME
        m.on(Event::ConfigApplied {
            url: HOME2.to_string(),
        }); // url changed -> navigate HOME2, home = HOME2
        assert_eq!(
            m.state(),
            &AppState::Online {
                url: HOME2.to_string()
            },
            "premise: navigated to the changed url"
        );

        m.on(Event::LinkChanged(Link::Offline)); // -> Offline
        let back = m.on(Event::LinkChanged(Link::Online));

        assert_eq!(
            back,
            vec![Effect::Navigate(HOME2.to_string())],
            "reconnect must use the url from the LAST applied config, not the stale original"
        );
    }

    /// After an outage nobody knows yet whether the site loads, so it comes before "touch to start".
    #[test]
    fn after_an_outage_the_site_comes_before_the_screensaver() {
        let mut m = online();
        m.on(Event::SiteShown);
        m.on(Event::LinkChanged(Link::Offline));
        m.on(Event::ScreensaverDue);
        assert_eq!(m.on(Event::LinkChanged(Link::Online)), CLEAR.to_vec());
        m.on(Event::ScreensaverDue);
        let home = vec![Effect::Navigate(HOME.to_string())];
        assert_eq!(m.on(Event::ProfileCleared), home);
    }

    // ---- Task 3: idle-reset gating + reconnect (rules 9, 10) ----

    // Rule 9 (THE PRIVACY GATE, spec §3.5) — Online + IdleExpired with clear_data_on_reset=true
    // must ONLY emit ClearProfile{full:true} and gate re-display behind Clearing.
    // It must NOT emit any Navigate here: navigating home before the clear completes would
    // display the fresh session over un-cleared data — the exact leak §3.5 exists to prevent.
    #[test]
    fn idle_reset_with_clear_gates_display_behind_clearprofile() {
        let mut m = online(); // idle_clear = true

        let fx = m.on(Event::IdleExpired);

        assert_eq!(
            fx,
            CLEAR.to_vec(),
            "idle reset with clear takes the old page down (splash), then clears"
        );
        assert!(
            !fx.iter().any(|e| matches!(e, Effect::Navigate(_))),
            "the privacy gate: NO Navigate may be emitted before the clear completes"
        );
        assert_eq!(
            m.state(),
            &AppState::Clearing,
            "re-display is gated: the machine parks in Clearing until ProfileCleared"
        );
    }

    // Rule 9 (the gate HOLDS) — while Clearing, an event that would normally show content must
    // NOT re-display. Kills a mutation that lets a stray event navigate before the clear lands.
    #[test]
    fn clearing_does_not_redisplay_on_a_stray_event() {
        let mut m = online();
        m.on(Event::IdleExpired); // -> Clearing
        let gated = AppState::Clearing;
        assert_eq!(m.state(), &gated, "premise: gated in Clearing");

        // A LinkChanged(Online) would normally show content; a second IdleExpired might re-fire.
        let a = m.on(Event::LinkChanged(Link::Online));
        assert!(
            !a.iter().any(|e| matches!(e, Effect::Navigate(_))),
            "no Navigate may escape the gate while Clearing"
        );
        assert_eq!(
            m.state(),
            &gated,
            "state stays Clearing under a stray LinkChanged"
        );

        let b = m.on(Event::IdleExpired);
        assert!(
            !b.iter().any(|e| matches!(e, Effect::Navigate(_))),
            "no Navigate may escape the gate on a repeated IdleExpired"
        );
        assert_eq!(
            m.state(),
            &gated,
            "state stays Clearing under a repeated IdleExpired"
        );
    }

    // Rule 9 (resume) — ProfileCleared releases the gate: NOW navigate home over the cleared
    // profile and return to Online.
    #[test]
    fn profile_cleared_resumes_gated_target_online() {
        let mut m = online();
        m.on(Event::IdleExpired); // -> Clearing

        let fx = m.on(Event::ProfileCleared);

        assert_eq!(
            fx,
            vec![Effect::Navigate(HOME.to_string())],
            "the clear finished: NOW navigate home over the cleared profile"
        );
        assert_eq!(
            m.state(),
            &AppState::Online {
                url: HOME.to_string()
            },
            "resume into the gated target"
        );
    }

    // Rule 9 (no-clear path) — Online + IdleExpired with clear_data_on_reset=false reloads home
    // directly: Navigate + Online, with NO ClearProfile and without ever entering Clearing.
    #[test]
    fn idle_reset_without_clear_reloads_home_directly() {
        let mut m = Machine::new(cfg_no_clear());
        m.on(Event::ConfigApplied {
            url: HOME.to_string(),
        });
        assert_eq!(
            m.state(),
            &AppState::Online {
                url: HOME.to_string()
            },
            "premise: online"
        );

        let fx = m.on(Event::IdleExpired);

        assert_eq!(
            fx,
            vec![Effect::Navigate(HOME.to_string())],
            "no-clear idle reset reloads home fresh, directly"
        );
        assert!(
            !fx.iter().any(|e| matches!(e, Effect::ClearProfile { .. })),
            "no-clear path must NOT clear the profile"
        );
        assert_eq!(
            m.state(),
            &AppState::Online {
                url: HOME.to_string()
            },
            "no-clear idle reset never parks in Clearing"
        );
    }

    // Rule 9 (guard) — IdleExpired from a non-Online state is a no-op (no panic, no effect).
    #[test]
    fn idle_expired_from_non_online_is_a_noop() {
        // Fresh Boot.
        let mut boot = Machine::new(cfg());
        let fx = boot.on(Event::IdleExpired);
        assert!(fx.is_empty(), "IdleExpired from Boot is a no-op");
        assert_eq!(boot.state(), &AppState::Boot, "Boot unchanged");

        // Offline.
        let mut off = online();
        off.on(Event::LinkChanged(Link::Offline));
        assert_eq!(off.state(), &AppState::Offline, "premise: offline");
        let fx = off.on(Event::IdleExpired);
        assert!(fx.is_empty(), "IdleExpired from Offline is a no-op");
        assert_eq!(off.state(), &AppState::Offline, "Offline unchanged");
    }

    // Rule 9 (mirror) — ProfileCleared while NOT in Clearing is a no-op: only the async clear
    // that entered Clearing can release the gate, so a stray ProfileCleared (e.g. delivered
    // late, after the machine already resumed) must not re-navigate or change state. Mirror of
    // reconnected_while_online_is_a_noop; pins the catch-all rather than a stray Clearing arm.
    #[test]
    fn profile_cleared_outside_clearing_is_a_noop() {
        let mut m = online();

        let fx = m.on(Event::ProfileCleared);

        assert!(
            fx.is_empty(),
            "ProfileCleared while not Clearing must emit nothing"
        );
        assert_eq!(
            m.state(),
            &AppState::Online {
                url: HOME.to_string()
            },
            "ProfileCleared while not Clearing must not change state"
        );
    }

    // One failed load with a healthy network: only the re-sent config brings the site back.
    #[test]
    fn a_resent_config_brings_the_site_back_from_the_video() {
        let mut m = online();
        m.on(Event::NavigationFailed);

        assert!(m.on(Event::LinkChanged(Link::Offline)).is_empty());
        assert_eq!(
            m.on(home_applied()),
            vec![Effect::Navigate(HOME.to_string())]
        );
    }

    // ---- An idle reset that lands off the site is owed, not dropped ----

    fn home_applied() -> Event {
        Event::ConfigApplied {
            url: HOME.to_string(),
        }
    }

    #[test]
    fn an_idle_reset_missed_while_offline_clears_before_home_returns() {
        for way_back in [Event::LinkChanged(Link::Online), home_applied()] {
            let mut m = online();
            m.on(Event::NavigationFailed);
            assert_eq!(m.state(), &AppState::Offline, "premise: on the video");
            assert!(m.on(Event::IdleExpired).is_empty(), "nothing to show yet");

            assert_eq!(m.on(way_back.clone()), CLEAR, "{way_back:?}");
            assert_eq!(
                m.on(Event::ProfileCleared),
                vec![Effect::Navigate(HOME.to_string())]
            );

            // Paid once: the next detour goes straight home.
            m.on(Event::LinkChanged(Link::Offline));
            assert_eq!(
                m.on(way_back),
                vec![Effect::Navigate(HOME.to_string())],
                "the clear must not repeat"
            );
        }
    }

    #[test]
    fn no_clear_is_owed_when_clear_data_on_reset_is_off() {
        let mut m = Machine::new(cfg_no_clear());
        m.on(home_applied());
        m.on(Event::LinkChanged(Link::Offline));
        m.on(Event::IdleExpired);

        assert_eq!(
            m.on(Event::LinkChanged(Link::Online)),
            vec![Effect::Navigate(HOME.to_string())]
        );
    }

    // ---- screen saver ---------------------------------------------------------------

    fn online_with(cfg: MachineConfig) -> Machine {
        let mut m = Machine::new(cfg);
        m.on(Event::ConfigApplied { url: HOME.into() });
        m.on(Event::ProfileCleared);
        m.on(Event::SiteShown);
        m
    }

    fn home() -> Vec<Effect> {
        vec![Effect::Navigate(HOME.into())]
    }

    #[test]
    fn the_screensaver_starts_after_the_data_is_deleted_and_a_touch_opens_home() {
        let mut m = online_with(cfg());
        assert_eq!(m.on(Event::ScreensaverDue), CLEAR);
        assert_eq!(m.on(Event::ProfileCleared), [Effect::ShowScreensaver]);
        assert_eq!(*m.state(), AppState::Screensaver);
        assert_eq!(m.on(Event::Touched), home());
    }

    #[test]
    fn without_clearing_the_screensaver_starts_at_once() {
        let mut m = online_with(MachineConfig { idle_clear: false });
        assert_eq!(m.on(Event::ScreensaverDue), [Effect::ShowScreensaver]);
        assert_eq!(m.on(Event::Touched), home());
    }

    /// Both timers can be set to the same time.
    #[test]
    fn a_screensaver_due_during_an_idle_reset_follows_the_clear() {
        let mut m = online_with(cfg());
        m.on(Event::IdleExpired);
        assert!(m.on(Event::ScreensaverDue).is_empty());
        assert_eq!(m.on(Event::ProfileCleared), [Effect::ShowScreensaver]);
    }

    /// The timer reports every second, and the settings are applied again every few minutes.
    #[test]
    fn a_running_screensaver_is_left_alone() {
        let mut m = online_with(MachineConfig { idle_clear: false });
        m.on(Event::ScreensaverDue);
        for event in [
            Event::ScreensaverDue,
            Event::IdleExpired,
            Event::ConfigApplied { url: HOME.into() },
            Event::LinkChanged(Link::Online),
            Event::NavigationFailed,
        ] {
            assert!(m.on(event.clone()).is_empty(), "{event:?}");
        }
        assert_eq!(*m.state(), AppState::Screensaver);
    }

    #[test]
    fn without_a_connection_the_offline_video_plays_instead() {
        let mut m = online_with(MachineConfig { idle_clear: false });
        m.on(Event::ScreensaverDue);
        assert_eq!(m.on(Event::LinkChanged(Link::Offline)), [Effect::ShowVideo]);
        assert!(m.on(Event::ScreensaverDue).is_empty());
        assert_eq!(m.on(Event::LinkChanged(Link::Online)), home());
        m.on(Event::SiteShown);
        assert_eq!(m.on(Event::ScreensaverDue), [Effect::ShowScreensaver]);
    }

    /// The network is fine but the site is not: every retry is `Online` until it fails.
    #[test]
    fn the_screensaver_never_covers_a_site_that_does_not_load() {
        let mut m = online_with(MachineConfig { idle_clear: false });
        m.on(Event::NavigationFailed);
        assert_eq!(m.on(home_applied()), home());
        assert!(m.on(Event::ScreensaverDue).is_empty());
        assert_eq!(m.on(Event::NavigationFailed), [Effect::ShowVideo]);
    }

    #[test]
    fn a_connection_lost_while_clearing_leads_to_the_offline_video() {
        let mut m = online_with(cfg());
        m.on(Event::ScreensaverDue);
        m.on(Event::LinkChanged(Link::Offline));
        m.on(Event::ScreensaverDue);
        assert_eq!(m.on(Event::ProfileCleared), [Effect::ShowVideo]);
        assert_eq!(m.on(Event::LinkChanged(Link::Online)), home());
    }

    #[test]
    fn a_screensaver_missed_while_offline_clears_before_home_returns() {
        let mut m = online_with(cfg());
        m.on(Event::LinkChanged(Link::Offline));
        m.on(Event::ScreensaverDue);
        assert_eq!(m.on(Event::LinkChanged(Link::Online)), CLEAR);
        assert_eq!(m.on(Event::ProfileCleared), home());
    }

    #[test]
    fn a_crash_opens_what_was_on_the_screen_again() {
        let mut m = online_with(MachineConfig { idle_clear: false });
        assert_eq!(m.on(Event::PageDied), home());
        m.on(Event::SiteShown);
        m.on(Event::ScreensaverDue);
        assert_eq!(m.on(Event::PageDied), home());
        m.on(Event::LinkChanged(Link::Offline));
        assert_eq!(m.on(Event::PageDied), [Effect::ShowVideo]);
    }

    /// The site would come back with the login of the last visitor.
    #[test]
    fn a_crash_does_not_open_the_site_before_the_data_is_deleted() {
        let mut m = online_with(cfg());
        m.on(Event::IdleExpired);
        assert!(m.on(Event::PageDied).is_empty());
        assert_eq!(m.on(Event::ProfileCleared), home());
        m.on(Event::LinkChanged(Link::Offline));
        m.on(Event::IdleExpired);
        assert_eq!(m.on(Event::PageDied), [Effect::ShowVideo]);
        assert_eq!(m.on(Event::LinkChanged(Link::Online)), CLEAR);
    }

    /// Going back from the site shows the screen saver's page again.
    #[test]
    fn a_touch_on_a_screensaver_that_came_back_opens_home() {
        let mut m = online_with(cfg());
        assert_eq!(m.on(Event::Touched), home());
    }

    #[test]
    fn a_touch_while_clearing_does_nothing() {
        let mut m = online_with(cfg());
        m.on(Event::ScreensaverDue);
        assert!(m.on(Event::Touched).is_empty());
        assert_eq!(*m.state(), AppState::Clearing);
    }

    /// The network lets the site through, but not the address of the connection check.
    #[test]
    fn a_site_that_opens_counts_as_a_connection() {
        let mut m = online();
        m.on(Event::SiteShown);
        m.on(Event::LinkChanged(Link::Offline));
        m.on(Event::ConfigApplied { url: HOME.into() }); // the retry
        m.on(Event::SiteShown);
        m.on(Event::ScreensaverDue);
        assert_eq!(
            m.on(Event::ProfileCleared),
            vec![Effect::ShowScreensaver],
            "not the offline video, which a touch does not end"
        );
    }

    #[test]
    fn a_page_that_keeps_dying_waits_for_the_retry() {
        let mut m = online();
        assert_eq!(m.on(Event::PageDiedAgain), vec![Effect::ShowVideo]);
        assert_eq!(*m.state(), AppState::Offline);
        assert!(m.on(Event::PageDiedAgain).is_empty(), "the video dies too");
        assert_eq!(
            m.on(Event::ConfigApplied { url: HOME.into() }),
            vec![Effect::Navigate(HOME.into())]
        );
    }

    #[test]
    fn a_screen_saver_that_keeps_dying_waits_for_the_retry() {
        let mut m = Machine::new(cfg_no_clear());
        m.on(Event::ConfigApplied { url: HOME.into() });
        m.on(Event::SiteShown);
        m.on(Event::ScreensaverDue);
        assert_eq!(m.on(Event::PageDiedAgain), vec![Effect::ShowVideo]);
        assert_eq!(*m.state(), AppState::Offline);
    }

    #[test]
    fn a_reset_without_clearing_waits_for_the_new_page_too() {
        let mut m = Machine::new(cfg_no_clear());
        m.on(Event::ConfigApplied { url: HOME.into() });
        m.on(Event::SiteShown);
        m.on(Event::IdleExpired);
        assert!(m.is_waiting(), "or the last visitor's page could stay");
    }

    /// An address with a `#` only scrolls: no new page, so no `SiteShown`.
    #[test]
    fn the_site_stays_shown_over_a_reset_that_keeps_the_page() {
        let mut m = Machine::new(cfg_no_clear());
        let url = format!("{HOME}#/start");
        m.on(Event::ConfigApplied { url });
        m.on(Event::SiteShown);
        m.on(Event::IdleExpired);
        assert!(!m.is_waiting());
        assert_eq!(m.on(Event::ScreensaverDue), vec![Effect::ShowScreensaver]);
    }

    #[test]
    fn it_waits_for_the_site_until_something_is_on_the_screen() {
        let mut m = online();
        assert!(m.is_waiting());
        m.on(Event::SiteShown);
        assert!(!m.is_waiting());
        m.on(Event::PageDied);
        assert!(m.is_waiting(), "opened again");
        m.on(Event::NavigationFailed);
        assert!(!m.is_waiting(), "the offline video");
    }
}
