// Copy or cut in the page, giving the text and leaving the clipboard of the browser alone.
//
// Ported from Orca (https://github.com/stablyai/orca) at commit f1b33602821c:
// src/renderer/src/components/browser-pane/stream-remote/remote-browser-clipboard-command.ts.
// Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
(command, chord) => {
  let doc = document;
  let target = doc.activeElement || doc.body;
  // Editors inside shadow roots or same-origin frames hold the real focus and selection.
  for (;;) {
    if (target && target.shadowRoot && target.shadowRoot.activeElement) {
      target = target.shadowRoot.activeElement;
    } else if (target && target.contentDocument && target.contentDocument.activeElement) {
      doc = target.contentDocument;
      target = doc.activeElement;
    } else {
      break;
    }
  }
  // Focus is in a frame that this script cannot reach: the page is given the key instead.
  if (!target || ['IFRAME', 'FRAME', 'FENCEDFRAME', 'OBJECT', 'EMBED'].includes(target.tagName)) {
    return { forward: true };
  }
  const view = doc.defaultView;
  const selection = doc.getSelection();
  const keyInit = { ...chord, bubbles: true, cancelable: true, composed: true };
  const field = target instanceof view.HTMLInputElement || target instanceof view.HTMLTextAreaElement ? target : null;
  const hasFieldSelection = field && typeof field.selectionStart === 'number';
  const run = () => {
    // As with native input, a page that handles the keydown (a terminal in the page) cancels the copy.
    if (!target.dispatchEvent(new view.KeyboardEvent('keydown', keyInit))) {
      return null;
    }
    const clipboardData = new view.DataTransfer();
    const event = new view.ClipboardEvent(command, { bubbles: true, cancelable: true, composed: true, clipboardData });
    const start = !field && selection && !selection.isCollapsed ? selection.getRangeAt(0).startContainer : null;
    const eventTarget = start ? (start.nodeType === 1 ? start : start.parentElement) || target : target;
    // Editors such as Monaco and CodeMirror supply their own text and do their own cut.
    if (!eventTarget.dispatchEvent(event)) {
      return clipboardData.getData('text/plain');
    }
    if (field && field.type === 'password') {
      return null;
    }
    const text = hasFieldSelection ? field.value.slice(field.selectionStart, field.selectionEnd) : String(selection ?? '');
    if (command === 'cut') {
      // As with native cut, only an editable selection is cut; deleting keeps the undo history of the page.
      if (!text || !doc.queryCommandEnabled('delete')) {
        return null;
      }
      doc.execCommand('delete');
    }
    return text;
  };
  const text = run();
  target.dispatchEvent(new view.KeyboardEvent('keyup', keyInit));
  return { text };
}
