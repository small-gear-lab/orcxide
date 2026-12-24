// What a context menu at a point of the page is about. It reads and changes nothing but the keyboard: a field that
// is pressed on takes it, so that what is pasted goes there.
(x, y) => {
  let element = document.elementFromPoint(x, y);
  while (element && element.shadowRoot) {
    const inner = element.shadowRoot.elementFromPoint(x, y);
    if (!inner || inner === element) break;
    element = inner;
  }
  const link = element && element.closest('a[href],area[href]');
  const image = element && element.closest('img');
  const field = element && element.closest('input,textarea,[contenteditable]');
  const textual = field && (field.isContentEditable || field.tagName === 'TEXTAREA'
    || /^(text|search|url|tel|email|password|number)$/.test(field.type));
  const editable = Boolean(textual && !field.disabled && !field.readOnly);
  if (editable && !field.contains(document.activeElement)) field.focus();
  let selection = String(getSelection());
  const active = document.activeElement;
  if (active && typeof active.selectionStart === 'number' && active.type !== 'password') {
    selection = active.value.slice(active.selectionStart, active.selectionEnd);
  }
  let picture = null;
  if (image) {
    const box = image.getBoundingClientRect();
    picture = { x: box.x + scrollX, y: box.y + scrollY, width: box.width, height: box.height };
  }
  return {
    editable,
    link: link ? String(link.href.baseVal ?? link.href) : '',
    image: image ? image.currentSrc || image.src : '',
    picture,
    selection,
    url: location.href,
  };
}
