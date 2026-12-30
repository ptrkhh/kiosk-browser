// Bundled document-start keyboard. It deliberately uses only DOM construction and
// direct style/property writes: deployed pages cannot block it with a page CSP and
// it has no external asset, font, inline handler, or data URI dependency.
// `touchOnly` is set by inject.rs: a mouse click then opens nothing.
// Tested by packaging/smoke/keyboard-test.html.
(function () {
  var active = null;
  var panel = null;
  var shifted = false;
  var symbols = false;
  var touched = false;
  var draft = '';
  var written = '';

  function isTextEntry(el) {
    if (!el || el.nodeType !== 1) return false;
    if (el.readOnly || el.disabled) return false;
    if (el.tagName === 'TEXTAREA' || el.isContentEditable) return true;
    if (el.tagName !== 'INPUT') return false;
    var type = (el.getAttribute('type') || 'text').toLowerCase();
    return ['text', 'search', 'url', 'tel', 'email', 'password', 'number'].indexOf(type) !== -1;
  }

  function dispatchInput(el, data) {
    try {
      el.dispatchEvent(new InputEvent('input', {
        bubbles: true,
        inputType: data ? 'insertText' : 'deleteContentBackward',
        data: data || null
      }));
    } catch (_) {
      el.dispatchEvent(new Event('input', { bubbles: true }));
    }
  }

  // React puts its own `value` property on a field and ignores changes made through it, so
  // use the browser's own setter.
  function setValue(el, value) {
    var type = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement : HTMLInputElement;
    Object.getOwnPropertyDescriptor(type.prototype, 'value').set.call(el, value);
  }

  // A number field drops "1." on the way to "1.5", so its text is kept in `draft` until the page
  // changes the field.
  function text(el) {
    var value = String(el.value || '');
    return el.type === 'number' && value === written ? draft : value;
  }

  function setText(el, value, caret, data) {
    if (el.type === 'number') {
      value = value.replace(',', '.');
      if (!/^-?\d*\.?\d*$/.test(value)) return;
      draft = value;
      value = value.replace(/[-.]+$/, '');
    } else if (data && el.maxLength >= 0 && value.length > el.maxLength) {
      return;
    }
    setValue(el, value);
    written = el.value;
    try { el.setSelectionRange(caret, caret); } catch (_) {}
    dispatchInput(el, data);
  }

  function insertText(el, data) {
    if (el.isContentEditable) {
      document.execCommand('insertText', false, data);
      return;
    }
    var value = text(el);
    var start = typeof el.selectionStart === 'number' ? el.selectionStart : value.length;
    var end = typeof el.selectionEnd === 'number' ? el.selectionEnd : start;
    setText(el, value.slice(0, start) + data + value.slice(end), start + data.length, data);
  }

  function backspace(el) {
    if (el.isContentEditable) {
      document.execCommand('delete', false, null);
      return;
    }
    var value = text(el);
    var start = typeof el.selectionStart === 'number' ? el.selectionStart : value.length;
    var end = typeof el.selectionEnd === 'number' ? el.selectionEnd : start;
    if (start === end && start > 0) start -= 1;
    if (start === end) return;
    setText(el, value.slice(0, start) + value.slice(end), start, null);
  }

  function press(el, type, key, keyCode) {
    return el.dispatchEvent(new KeyboardEvent(type, {
      key: key, code: key.length > 1 ? key : '', keyCode: keyCode, which: keyCode,
      bubbles: true, cancelable: true, composed: true
    }));
  }

  function enter(el) {
    if (press(el, 'keydown', 'Enter', 13) && press(el, 'keypress', 'Enter', 13)) {
      if (el.tagName === 'TEXTAREA' || el.isContentEditable) {
        insertText(el, '\n');
      } else if (el.form) {
        el.dispatchEvent(new Event('change', { bubbles: true }));
        var submit = el.form.querySelector('button:not([type]),[type=submit],[type=image]');
        if (submit) submit.click();
        else el.form.requestSubmit();
      }
    }
    press(el, 'keyup', 'Enter', 13);
  }

  // The codes of a real keyboard: number fields often refuse everything else. For the other signs
  // 229, which the keyboards of phones send.
  function keyCode(data) {
    if (/[a-z0-9 ]/i.test(data)) return data.toUpperCase().charCodeAt(0);
    return { ',': 188, '-': 189, '.': 190, '/': 191 }[data] || 229;
  }

  function type(el, data) {
    if (press(el, 'keydown', data, keyCode(data))) insertText(el, data);
    press(el, 'keyup', data, keyCode(data));
  }

  function erase(el) {
    if (press(el, 'keydown', 'Backspace', 8)) backspace(el);
    press(el, 'keyup', 'Backspace', 8);
  }

  function pressed(key) {
    if (!active) return;
    if (key === 'shift') {
      shifted = !shifted;
    } else if (key === 'symbols') {
      symbols = !symbols;
    } else if (key === 'backspace') {
      erase(active);
    } else if (key === 'enter') {
      enter(active);
    } else if (key === 'space') {
      type(active, ' ');
    } else {
      type(active, shifted && !symbols ? key.toUpperCase() : key);
      shifted = false;
    }
    rebuild();
  }

  function hide() {
    if (!panel) return;
    if (active && !active.isContentEditable && 'dispatchEvent' in active) {
      try { active.dispatchEvent(new Event('change', { bubbles: true })); } catch (_) {}
    }
    panel.remove();
    panel = null;
    active = null;
    shifted = false;
    symbols = false;
  }

  function keyLabel(key) {
    if (key === 'backspace') return '⌫';
    if (key === 'shift') return shifted ? '⇧' : 'shift';
    if (key === 'symbols') return symbols ? 'abc' : '123';
    if (key === 'space') return 'space';
    if (key === 'enter') return '⏎';
    return shifted && !symbols ? key.toUpperCase() : key;
  }

  function makeKey(key) {
    var button = document.createElement('button');
    button.type = 'button';
    button.textContent = keyLabel(key);
    button.setAttribute('aria-label', key);
    var width = key === 'space' ? '30vw;max-width:360px' : '8vw;max-width:84px';
    // "all" keeps the page's own style for buttons away.
    button.style.cssText = 'all:initial;box-sizing:border-box;text-align:center;width:' + width + ';height:52px;margin:3px;padding:0;border:1px solid #777;border-radius:6px;background:#222;color:#fff;font:20px sans-serif;user-select:none;-webkit-user-select:none;touch-action:manipulation;';
    return button;
  }

  function rebuild() {
    if (!panel) return;
    while (panel.firstChild) panel.removeChild(panel.firstChild);
    var rows = symbols
      ? ['1234567890', '-_=+/#$%&*', '()!?:;,\'"\\', '[]{}<>|~^`']
      : ['qwertyuiop', 'asdfghjkl', 'zxcvbnm'];
    rows.forEach(function (row) {
      var line = document.createElement('div');
      line.style.cssText = 'display:flex;justify-content:center;flex-wrap:wrap;';
      for (var i = 0; i < row.length; i += 1) line.appendChild(makeKey(row[i]));
      panel.appendChild(line);
    });
    var controls = document.createElement('div');
    controls.style.cssText = 'display:flex;justify-content:center;flex-wrap:wrap;';
    ['shift', 'symbols', '@', 'space', '.', 'backspace', 'enter'].forEach(function (key) {
      controls.appendChild(makeKey(key));
    });
    panel.appendChild(controls);
  }

  // Everything outside an open modal dialog is dead, and everything outside a popover or a full
  // screen element is behind it, so the keyboard has to be in it.
  function place(el) {
    for (var node = el; node; node = node.parentNode || node.host) {
      if (node.matches && node.matches(':is(:modal,:popover-open,:fullscreen)')) return node;
    }
    return document.body;
  }

  // The keyboard is a popover itself. The last one that opened is above all others.
  function raise() {
    if (!panel.showPopover) return;
    if (panel.matches(':popover-open')) panel.hidePopover();
    panel.showPopover();
  }

  // The field with the focus, also inside web components.
  function focused() {
    var el = document.activeElement;
    while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement;
    return el;
  }

  function show(el) {
    if (!isTextEntry(el)) return;
    active = el;
    draft = written = String(el.value || '');
    // Keeps the system's own on-screen keyboard closed.
    el.inputMode = 'none';
    if (!panel) {
      symbols = el.type === 'number' || el.type === 'tel';
      panel = document.createElement('div');
      panel.id = 'kiosk-osk';
      panel.popover = 'manual';
      panel.setAttribute('role', 'group');
      panel.setAttribute('aria-label', 'On-screen keyboard');
      panel.style.cssText = 'all:initial;display:block;position:fixed;z-index:2147483647;left:0;right:0;padding:4px;background:rgba(0,0,0,.92);color:#fff;user-select:none;-webkit-user-select:none;';
      // On the other half of the screen, so it never covers the field.
      var box = el.getBoundingClientRect();
      panel.style[box.top + box.height / 2 > innerHeight / 2 ? 'top' : 'bottom'] = '0';
      place(el).appendChild(panel);
      raise();
    }
    rebuild();
  }

  // The page may open a popover later, such as a list of suggestions.
  setInterval(function () {
    if (!panel) return;
    var covered = Array.prototype.some.call(panel.querySelectorAll('button'), function (button) {
      var box = button.getBoundingClientRect();
      var hit = panel.getRootNode().elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
      return hit && hit !== button; // nothing: the key is outside the screen
    });
    if (covered) raise();
  }, 300);
  // The page must not see presses on the keyboard: many search boxes close at a press outside of
  // them. This is the first listener on the window.
  ['pointerdown', 'pointerup', 'mousedown', 'mouseup', 'touchstart', 'touchend', 'click'].forEach(function (name) {
    window.addEventListener(name, function (event) {
      if (!panel || event.composedPath().indexOf(panel) === -1) return;
      event.stopImmediatePropagation();
      // The field keeps the focus.
      if (name === 'pointerdown' || name === 'mousedown') event.preventDefault();
      var key = name === 'pointerdown' && event.composedPath()[0].getAttribute('aria-label');
      if (key && event.composedPath()[0] !== panel) pressed(key);
    }, true);
  });
  document.addEventListener('pointerdown', function (event) {
    touched = event.pointerType !== 'mouse';
  }, true);
  document.addEventListener('focusin', function (event) {
    if (!touchOnly || touched) show(event.composedPath()[0]);
  }, true);
  // There is no focusin for a field that already has the focus, nor when the focus moves
  // inside a web component.
  document.addEventListener('click', function (event) {
    var field = focused();
    if (field === active) return;
    hide();
    if (field && field.contains(event.composedPath()[0]) && (!touchOnly || touched)) show(field);
  }, true);
  document.addEventListener('focusout', function () { hide(); }, true);
}());
