//! Document-start injection assembly (P1-D2b Task 6, spec §7 M1/M8).
//!
//! [`build_injection`] is pure and host-tested: it only assembles a `String` of JS,
//! it never touches WebView2. The one caller is `main.rs`'s `.setup()`, which passes
//! the result to `WebviewWindowBuilder::initialization_script` — Tauri/WebView2 runs
//! `initialization_script` content BEFORE any page script on every navigation
//! (`Document Created`, i.e. "document-start"), so this is the right place for
//! controls that must never race page JS (the `user-select`/drag/print overrides) or
//! that must survive every navigation without re-injection (the cursor-autohide
//! timer).
//!
//! `initialization_script` may be called only ONCE per webview (a second call
//! clobbers the first) and is set at
//! BUILD time from the just-booted config. **A later config change to
//! `display.cursor_autohide_seconds` or `input.allow_text_selection` does NOT take
//! effect until the next process restart** (the nightly reload, spec §7) — there is
//! no live-reinjection path, by design (re-registering `initialization_script` after
//! the fact is not an operation WebView2 exposes).

/// Assembles the document-start control script.
///
/// * `cursor_autohide_seconds == 0` ⇒ the autohide feature is off; the timer block is
///   omitted entirely (not just parameterized to a no-op), so there is nothing for a
///   page to observe or disable.
/// * `select_text == true` ⇒ the operator has opted IN to normal text selection; the
///   `user-select: none` rule (and its `input`/`textarea` carve-out, which would be
///   meaningless without the blanket rule) is omitted. Drag/drop and print blocking
///   apply either way — those are not "text selection" controls.
/// * `touch_only_keyboard`: a mouse click does not open the on-screen keyboard. On Linux it
///   opens for every field, because the kiosk's screen has no other keyboard there.
pub fn build_injection(
    cursor_autohide_seconds: u64,
    select_text: bool,
    touch_only_keyboard: bool,
) -> String {
    let mut script = String::from("(function(){\n");

    if !select_text {
        script.push_str(
            "var style=document.createElement('style');\
             style.textContent='*{user-select:none;-webkit-user-select:none}\
             input,textarea{user-select:text;-webkit-user-select:text}';\
             function addStyle(){document.documentElement.appendChild(style)}\
             if(document.documentElement)addStyle();\
             else document.addEventListener('DOMContentLoaded',addStyle);\n",
        );
    }

    script.push_str(
        "document.addEventListener('dragstart',function(e){e.preventDefault()},true);\n\
         document.addEventListener('drop',function(e){e.preventDefault()},true);\n",
    );

    script.push_str(
        "Object.defineProperty(window,\"print\",{value:()=>{},writable:false,configurable:false});\n\
         ['showOpenFilePicker','showSaveFilePicker','showDirectoryPicker'].forEach(function(n){delete window[n]});\n",
    );

    if cursor_autohide_seconds > 0 {
        let ms = cursor_autohide_seconds * 1000;
        script.push_str(&format!(
            "(function(){{var t;function cursor(c){{var d=document.documentElement;if(d)d.style.cursor=c}}\
             function hide(){{cursor('none')}}\
             function show(){{cursor('');clearTimeout(t);t=setTimeout(hide,{ms})}}\
             document.addEventListener('mousemove',show,true);show();}})();\n"
        ));
    }

    script.push_str(&format!("try{{var touchOnly={touch_only_keyboard};"));
    script.push_str(include_str!("keyboard.js"));
    script.push_str("}catch(e){}\n");

    script.push_str("})();\n");
    script
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_call_locks_selection_blocks_drag_and_print() {
        let s = build_injection(5, false, false);
        assert!(s.contains("user-select:none"));
        assert!(s.contains("input,textarea{user-select:text"));
        assert!(s.contains("'dragstart'"));
        assert!(s.contains("e.preventDefault()"));
        assert!(s.contains("'drop'"));
        assert!(s.contains(
            "Object.defineProperty(window,\"print\",{value:()=>{},writable:false,configurable:false});"
        ));
        assert!(s.contains("5000"));
    }

    /// Document-start runs before the parser creates `<html>` (WebView2), so nothing may
    /// touch `document.documentElement` unguarded: one throw aborts every later control.
    #[test]
    fn nothing_dereferences_the_document_element_before_it_exists() {
        let s = build_injection(5, false, false);
        assert!(!s.contains("document.documentElement.style"));
        assert!(s.contains("if(document.documentElement)addStyle();"));
        assert!(s.contains("'DOMContentLoaded',addStyle"));
    }

    #[test]
    fn zero_seconds_omits_the_autohide_timer() {
        let s = build_injection(0, false, false);
        assert!(!s.contains("setTimeout"));
        assert!(!s.contains("mousemove"));
    }

    #[test]
    fn select_text_true_omits_the_user_select_none_rule() {
        let s = build_injection(5, true, false);
        assert!(!s.contains("*{user-select:none"));
        // Drag/drop + print still apply regardless of text-selection choice.
        assert!(s.contains("'dragstart'"));
        assert!(s.contains("Object.defineProperty(window,\"print\""));
    }

    /// What the keyboard does is tested in a browser: `packaging/smoke/keyboard-test.html`.
    #[test]
    fn the_keyboard_is_told_whether_a_mouse_opens_it() {
        for touch_only in [true, false] {
            let s = build_injection(5, false, touch_only);
            assert!(s.contains(&format!("var touchOnly={touch_only};")));
            assert!(s.contains("kiosk-osk"));
        }
    }

    #[test]
    fn the_keyboard_sets_its_own_user_select_none_either_way() {
        let s = build_injection(5, true, true);
        assert!(s.contains("user-select"));
    }
}
