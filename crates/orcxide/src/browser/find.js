// Find in the page: marks every occurrence of `query` and scrolls to one of them. `by` is how many occurrences to go
// on from the one marked before: 0 for a new query, 1 for the next, -1 for the previous. An empty query takes the
// marks away. Gives the number of the marked occurrence, counted from 1, and how many there are.
(query, by) => {
  const ALL = 'orcxide-find';
  const ACTIVE = 'orcxide-find-active';
  CSS.highlights.delete(ALL);
  CSS.highlights.delete(ACTIVE);
  const before = window.orcxideFind;
  delete window.orcxideFind;
  if (!query || !document.body) return { active: 0, total: 0 };
  // The text that is shown, and which node each part of it comes from. No occurrence goes from one block into another.
  let text = '';
  const parts = [];
  let block = null;
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const element = node.parentElement;
    if (!element || element.closest('script,style,noscript,textarea,select')) continue;
    if (!element.checkVisibility({ visibilityProperty: true })) continue;
    let own = element;
    while (own.parentElement && getComputedStyle(own).display.startsWith('inline')) own = own.parentElement;
    if (own !== block) {
      text += '\u0000';
      block = own;
    }
    parts.push([text.length, node]);
    text += node.data;
  }
  const at = (position) => {
    let low = 0;
    let high = parts.length - 1;
    while (low < high) {
      const middle = (low + high + 1) >> 1;
      if (parts[middle][0] <= position) low = middle;
      else high = middle - 1;
    }
    return [parts[low][1], position - parts[low][0]];
  };
  // A space of the query is any run of white space: the source of a page breaks its lines anywhere.
  const escaped = query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&').replace(/\s+/g, '\\s+');
  const ranges = [];
  for (const found of text.matchAll(new RegExp(escaped, 'giu'))) {
    const range = new Range();
    range.setStart(...at(found.index));
    const [end, offset] = at(found.index + found[0].length - 1);
    range.setEnd(end, offset + 1);
    ranges.push(range);
  }
  if (!ranges.length) return { active: 0, total: 0 };
  let active;
  if (by && before && before.query === query) {
    active = (((before.active + by) % ranges.length) + ranges.length) % ranges.length;
  } else {
    // The first one that is not above what is shown.
    active = Math.max(0, ranges.findIndex((range) => range.getBoundingClientRect().bottom > 0));
  }
  window.orcxideFind = { query, active };
  if (!document.orcxideFindStyle) {
    const sheet = new CSSStyleSheet();
    sheet.replaceSync(`::highlight(${ALL}) { background: #ffff00; color: #000000 }
      ::highlight(${ACTIVE}) { background: #ff9632; color: #000000 }`);
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
    document.orcxideFindStyle = true;
  }
  const marked = new Highlight(ranges[active]);
  marked.priority = 1;
  CSS.highlights.set(ALL, new Highlight(...ranges));
  CSS.highlights.set(ACTIVE, marked);
  const shown = ranges[active].getBoundingClientRect();
  if (shown.top < 0 || shown.bottom > innerHeight || shown.left < 0 || shown.right > innerWidth) {
    ranges[active].startContainer.parentElement.scrollIntoView({ block: 'center', inline: 'nearest' });
  }
  return { active: active + 1, total: ranges.length };
}
