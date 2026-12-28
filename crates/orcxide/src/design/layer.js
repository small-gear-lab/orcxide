// Ported from Orca (https://github.com/stablyai/orca) at commit ac959917b:
// src/main/browser/element-grab/grab-guest-overlay-script.ts (the outline and its label)
// Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
//
// What is drawn over the page while elements are picked: the outline of the one under the pointer, those chosen,
// and the numbers of the annotated ones. In a closed shadow root, so that the styles of the page do not reach it.
(boxes) => {
  'use strict';
  for (const old of document.querySelectorAll('[data-orcxide-picker]')) old.remove();
  if (!boxes.length) return;
  const host = document.createElement('div');
  host.setAttribute('data-orcxide-picker', '');
  host.style.cssText = 'position:absolute;left:0;top:0;width:0;height:0;z-index:2147483647;pointer-events:none';
  const root = host.attachShadow({ mode: 'closed' });
  const add = (css, text) => {
    const part = document.createElement('div');
    part.style.cssText = 'position:absolute;box-sizing:border-box;pointer-events:none;' + css;
    if (text) part.textContent = text;
    root.appendChild(part);
  };
  const font = 'font:11px/1.4 system-ui,sans-serif;white-space:nowrap;border-radius:4px;';
  for (const box of boxes) {
    const stays = box.fixed ? 'position:fixed;' : '';
    add(`${stays}left:${box.x}px;top:${box.y}px;width:${box.width}px;height:${box.height}px;border-radius:3px;`
      + 'border:2px solid rgba(255,255,255,0.9);background:rgba(255,255,255,0.08);'
      + 'box-shadow:0 0 0 1px rgba(0,0,0,0.3),0 2px 8px rgba(0,0,0,0.15)');
    if (box.label) {
      add(`${stays}left:${box.x}px;top:${box.y < 24 ? box.y + box.height + 4 : box.y - 22}px;padding:3px 8px;`
        + 'max-width:300px;overflow:hidden;text-overflow:ellipsis;background:rgba(30,30,30,0.92);color:#e5e5e5;'
        + font, box.label);
    }
    if (box.number) {
      add(`${stays}left:${Math.max(0, box.x + box.width - 10)}px;top:${Math.max(0, box.y - 10)}px;min-width:20px;`
        + 'height:20px;line-height:18px;padding:0 4px;text-align:center;border-radius:10px;border:1px solid #fff;'
        + 'background:#2563eb;color:#fff;font:600 11px/18px system-ui,sans-serif', String(box.number));
    }
  }
  document.documentElement.appendChild(host);
}
