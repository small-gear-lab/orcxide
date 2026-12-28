// Ported from Orca (https://github.com/stablyai/orca) at commit f1b33602821c:
// src/main/browser/element-grab/grab-guest-{foundation,content,element-context,react,dom-nav}-script.ts,
// src/shared/browser/element-grab/browser-picker-frame-dom.ts
// Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
//
// The element at a point of the page, described as Orca describes a picked element.
(x, y, steps) => {
  'use strict';
  // Orca's `browser-picker-frame-dom.ts`: into open shadow roots and into frames of the same origin.
  var pickerFrameDom = (function() {
  return {
    isNode(value) {
      return typeof value === 'object' && value !== null && 'nodeType' in value
    },
    isElement(value) {
      return this.isNode(value) && value.nodeType === 1
    },
    isDocument(value) {
      return this.isNode(value) && value.nodeType === 9
    },
    isShadowRoot(value) {
      return this.isNode(value) && value.nodeType === 11 && 'host' in value
    },
    nativeProp(key, target) {
      try {
        if (!target) {
          return undefined
        }
        const proto = (key === 'assignedSlot' ? globalThis.Element : globalThis.Node)?.prototype
        const getter = proto ? Object.getOwnPropertyDescriptor(proto, key)?.get : undefined
        const value = getter ? getter.call(target) : undefined
        return value !== undefined
          ? value
          : key === 'assignedSlot'
            ? this.isElement(target)
              ? target.assignedSlot
              : undefined
            : target[key]
      } catch {
        return undefined
      }
    },
    eachSafe(items, fn) {
      for (const item of items) {
        try {
          fn(item)
        } catch {}
      }
    },
    px(a, b) {
      return Number.parseFloat(a) + (b ? Number.parseFloat(b) : 0)
    },
    ownerDocument(node) {
      const doc = this.nativeProp('ownerDocument', node)
      return this.isDocument(doc) ? doc : null
    },
    isConnected(node) {
      return Boolean(this.nativeProp('isConnected', node))
    },
    parentNode(node) {
      const p = this.nativeProp('parentNode', node)
      return this.isNode(p) && typeof p.nodeType === 'number' ? p : null
    },
    parentElement(node) {
      const p = this.parentNode(node)
      return this.isElement(p) ? p : null
    },
    shadowRoot(el) {
      try {
        return this.isShadowRoot(el.shadowRoot) ? el.shadowRoot : null
      } catch {
        return null
      }
    },
    parent(el) {
      const slot = this.nativeProp('assignedSlot', el)
      const parent = this.isElement(slot) && slot.localName === 'slot' ? slot : this.parentNode(el)
      const resolved = this.isShadowRoot(parent) ? parent.host : parent
      return this.isElement(resolved) ? resolved : null
    },
    childDocument(element) {
      try {
        const isFrame =
          element.namespaceURI === 'http://www.w3.org/1999/xhtml' &&
          (element.localName === 'iframe' || element.localName === 'frame')
        const doc = isFrame && 'contentDocument' in element ? element.contentDocument : null
        return this.isDocument(doc) ? doc : null
      } catch {
        return null
      }
    },
    framesTo(owner, root) {
      if (!this.isDocument(owner)) {
        return null
      }
      const frames = []
      const seen = new Set()
      try {
        for (let current = owner; current !== root;) {
          if (!current || seen.has(current)) {
            return null
          }
          seen.add(current)
          const frame = current.defaultView?.frameElement ?? null
          if (!frame || !this.isConnected(frame) || this.childDocument(frame) !== current) {
            return null
          }
          frames.push(frame)
          current = this.ownerDocument(frame)
        }
        return frames
      } catch {
        return null
      }
    },
    frameBounds(frame, child, cache) {
      if (cache?.has(frame)) {
        return cache.get(frame) ?? null
      }
      const bounds = this.measureFrame(frame, child)
      cache?.set(frame, bounds)
      return bounds
    },
    measureFrame(frame, child) {
      const view = child.defaultView
      const outer = this.ownerDocument(frame)?.defaultView
      if (!view?.innerWidth || !view.innerHeight || !outer) {
        return null
      }
      try {
        const box = frame.getBoundingClientRect()
        const style = outer.getComputedStyle(frame)
        // A bounding rectangle can map translation and positive scale, including CSS zoom.
        const seen = new Set()
        for (let node = frame; node && !seen.has(node); node = this.parent(node)) {
          seen.add(node)
          const computed = node === frame ? style : outer.getComputedStyle(node)
          const transform = computed.transform
          if (transform && transform !== 'none') {
            const m =
              typeof DOMMatrixReadOnly === 'function' ? new DOMMatrixReadOnly(transform) : null
            if (!m?.is2D || m.b || m.c || m.a <= 0 || m.d <= 0) {
              return null
            }
          }
          if (
            (computed.rotate && computed.rotate !== 'none' && computed.rotate !== '0deg') ||
            computed.scale?.split(/\s+/).some((v) => Number.parseFloat(v) <= 0) ||
            (computed.perspective && computed.perspective !== 'none') ||
            (computed.offsetPath && computed.offsetPath !== 'none')
          ) {
            return null
          }
        }
        const left = this.px(style.borderLeftWidth, style.paddingLeft)
        const right = this.px(style.borderRightWidth, style.paddingRight)
        const top = this.px(style.borderTopWidth, style.paddingTop)
        const bottom = this.px(style.borderBottomWidth, style.paddingBottom)
        const width = this.px(style.width) + (style.boxSizing === 'border-box' ? 0 : left + right)
        const height = this.px(style.height) + (style.boxSizing === 'border-box' ? 0 : top + bottom)
        if (!(width > left + right && height > top + bottom && box.width > 0 && box.height > 0)) {
          return null
        }
        const sx = box.width / width
        const sy = box.height / height
        const vw = (width - left - right) * sx
        const vh = (height - top - bottom) * sy
        return {
          x: box.x + left * sx,
          y: box.y + top * sy,
          width: vw,
          height: vh,
          scaleX: vw / view.innerWidth,
          scaleY: vh / view.innerHeight
        }
      } catch {
        return null
      }
    },
    hit(root, x, y, boundsCache) {
      let scope = root
      let last = null
      let backgroundHost = null
      try {
        for (let depth = 0; depth < 64; depth += 1) {
          if (typeof scope.elementFromPoint !== 'function') {
            return last
          }
          const element = scope.elementFromPoint(x, y)
          if (!element || element === last || element === backgroundHost) {
            return last
          }
          backgroundHost = null
          const doc = this.ownerDocument(element)
          const shadow = this.shadowRoot(element)
          if (scope !== root && doc && (element === doc.body || element === doc.documentElement)) {
            if (!shadow) {
              return last
            }
            backgroundHost = element
            scope = shadow
            continue
          }
          last = element
          if (shadow) {
            scope = shadow
            continue
          }
          const child = this.childDocument(element)
          const bounds = child && this.frameBounds(element, child, boundsCache)
          if (!child || !bounds) {
            return last
          }
          x = (x - bounds.x) / bounds.scaleX
          y = (y - bounds.y) / bounds.scaleY
          scope = child
        }
      } catch {}
      return last
    },
    rect(element, root, clip = 'visible', boundsCache) {
      const owner = this.isConnected(element) ? this.ownerDocument(element) : null
      const frames = this.framesTo(owner, root)
      if (!frames || !owner) {
        return null
      }
      try {
        let rect = element.getBoundingClientRect()
        let child = owner
        for (const frame of frames) {
          const bounds = this.frameBounds(frame, child, boundsCache)
          const frameOwner = bounds ? this.ownerDocument(frame) : null
          if (!bounds || !frameOwner) {
            return null
          }
          const left = Math.min(bounds.width, Math.max(0, rect.left * bounds.scaleX))
          const top = Math.min(bounds.height, Math.max(0, rect.top * bounds.scaleY))
          const right = Math.max(0, Math.min(bounds.width, rect.right * bounds.scaleX))
          const bottom = Math.max(0, Math.min(bounds.height, rect.bottom * bounds.scaleY))
          if (clip === 'visible' && (right <= left || bottom <= top)) {
            return null
          }
          rect = new DOMRect(
            bounds.x + left,
            bounds.y + top,
            Math.max(0, right - left),
            Math.max(0, bottom - top)
          )
          child = frameOwner
        }
        return rect
      } catch {
        return null
      }
    }
  }
  })();
  function composedParent(el) {
    if (el.parentElement) return el.parentElement;
    var root = el.getRootNode ? el.getRootNode() : null;
    return root && root.host ? root.host : null;
  }


  // Picker state lives only in this closure; the private preload holds the returned control.
  var BUDGET = {
    textSnippetMaxLength: 200,
    nearbyTextEntryMaxLength: 200,
    nearbyTextMaxEntries: 10,
    htmlSnippetMaxLength: 4096,
    ancestorPathMaxEntries: 10,
    nearbyElementsMaxEntries: 6,
    nearbyElementMaxLength: 160,
    selectorMaxLength: 700,
    pathMaxLength: 900,
    cssClassesMaxLength: 500,
    selectedTextMaxLength: 500,
    sourceFileMaxLength: 500,
    reactComponentsMaxLength: 500
  };
  var TEXT_NODE_SCAN_LIMIT = 80;
  var NEARBY_ELEMENT_SCAN_LIMIT = 80;

  var SAFE_ATTRS = new Set([
    'id', 'class', 'name', 'type', 'role', 'href', 'src', 'alt',
    'title', 'placeholder', 'for', 'action', 'method'
  ]);

  var SECRET_PATTERNS = [
    'access_token', 'auth_token', 'api_key', 'apikey', 'client_secret',
    'oauth_state', 'x-amz-', 'session_id', 'sessionid', 'csrf',
    'secret', 'password', 'passwd'
  ];

  var SAFE_URL_PROTOCOLS = new Set(['http:', 'https:', 'file:']);

  var STYLE_PROPS = [
    'display', 'position', 'width', 'height', 'margin', 'padding',
    'color', 'backgroundColor', 'border', 'borderRadius', 'fontFamily',
    'fontSize', 'fontWeight', 'lineHeight', 'textAlign', 'zIndex'
  ];

  // Mirrors sliceAtCodeUnitLimit: guest scripts cannot import shared code.
  function sliceCodeUnits(s, limit) {
    if (limit <= 0) return '';
    if (s.length <= limit) return s;
    var code = s.charCodeAt(limit - 1);
    var end = code >= 0xd800 && code <= 0xdbff ? limit - 1 : limit;
    return s.slice(0, end);
  }

  function clampStr(s, max) {
    if (!s || typeof s !== 'string') return '';
    if (s.length <= max) return s;
    return sliceCodeUnits(s, max) + ' (truncated)';
  }

  function containsSecret(value) {
    if (!value) return false;
    var lower = value.toLowerCase();
    for (var i = 0; i < SECRET_PATTERNS.length; i++) {
      if (lower.indexOf(SECRET_PATTERNS[i]) !== -1) return true;
    }
    return false;
  }

  function sanitizeUrl(url) {
    try {
      var u = new URL(url);
      if (u.protocol === 'about:') {
        return u.toString() === 'about:blank' ? 'about:blank' : '';
      }
      if (!SAFE_URL_PROTOCOLS.has(u.protocol)) {
        return '';
      }
      u.search = '';
      u.hash = '';
      return u.toString();
    } catch (e) {
      // Never return unvalidated raw URLs on parse failure.
      return '';
    }
  }

  function createTextAccumulator() {
    return { text: '', pendingSpace: false };
  }

  function isWhitespaceCode(code) {
    return code === 32 || (code >= 9 && code <= 13) || code === 160 ||
      code === 5760 || (code >= 8192 && code <= 8202) || code === 8232 ||
      code === 8233 || code === 8239 || code === 8287 || code === 12288 ||
      code === 65279;
  }

  function appendTextSeparator(acc) {
    if (acc.text.length > 0) acc.pendingSpace = true;
  }

  function appendNormalizedText(acc, text, max) {
    var limit = max + 20;
    var value = String(text || '');
    for (var i = 0; i < value.length && acc.text.length < limit; i++) {
      var code = value.charCodeAt(i);
      if (isWhitespaceCode(code)) {
        if (acc.text.length > 0) acc.pendingSpace = true;
        continue;
      }
      if (acc.pendingSpace) {
        acc.text += ' ';
        acc.pendingSpace = false;
        if (acc.text.length >= limit) break;
      }
      acc.text += value.charAt(i);
    }
  }

  function finishAccumulatedText(acc, max) {
    return clampStr(acc.text, max);
  }

  function getBoundedText(el, max) {
    try {
      var doc = pickerFrameDom.ownerDocument(el) || document;
      var walker = doc.createTreeWalker(el, NodeFilter.SHOW_TEXT);
      var acc = createTextAccumulator();
      var inspected = 0;
      var node = walker.nextNode();
      while (node && acc.text.length < max + 20 && inspected < TEXT_NODE_SCAN_LIMIT) {
        inspected++;
        appendTextSeparator(acc);
        var remaining = max + 20 - acc.text.length - (acc.pendingSpace ? 1 : 0);
        if (remaining <= 0) break;
        appendNormalizedText(acc, sliceCodeUnits(node.nodeValue || '', remaining), max);
        node = walker.nextNode();
      }
      return finishAccumulatedText(acc, max);
    } catch (e) {
      return '';
    }
  }

  function getTextSnippet(el) {
    return getBoundedText(el, BUDGET.textSnippetMaxLength);
  }

  function getSelectedText(doc) {
    try {
      var selection = doc.getSelection();
      if (!selection || selection.rangeCount === 0) return '';
      var acc = createTextAccumulator();
      var inspected = 0;
      for (
        var i = 0;
        i < selection.rangeCount && acc.text.length < BUDGET.selectedTextMaxLength + 20;
        i++
      ) {
        var range = selection.getRangeAt(i);
        var walkerRoot = range.commonAncestorContainer;
        var walker = doc.createTreeWalker(
          walkerRoot,
          NodeFilter.SHOW_TEXT,
          {
            acceptNode: function(node) {
              if (range.intersectsNode && !range.intersectsNode(node)) {
                return NodeFilter.FILTER_REJECT;
              }
              return NodeFilter.FILTER_ACCEPT;
            }
          }
        );
        var node = walkerRoot.nodeType === Node.TEXT_NODE ? walkerRoot : walker.nextNode();
        while (
          node &&
          acc.text.length < BUDGET.selectedTextMaxLength + 20 &&
          inspected < TEXT_NODE_SCAN_LIMIT
        ) {
          inspected++;
          var textNode = node;
          var value = textNode.nodeValue || '';
          appendTextSeparator(acc);
          var remaining =
            BUDGET.selectedTextMaxLength + 20 - acc.text.length - (acc.pendingSpace ? 1 : 0);
          if (remaining <= 0) break;
          if (value) {
            var start = textNode === range.startContainer ? range.startOffset : 0;
            var end = textNode === range.endContainer ? range.endOffset : value.length;
            if (textNode === range.startContainer) {
              start = Math.min(start, value.length);
            }
            value = sliceCodeUnits(value.slice(start, end), remaining);
            appendNormalizedText(acc, value, BUDGET.selectedTextMaxLength);
          }
          node = walker.nextNode();
        }
      }
      return finishAccumulatedText(acc, BUDGET.selectedTextMaxLength);
    } catch (e) {
      return '';
    }
  }

  function getHtmlSnippet(el) {
    var clone = el.cloneNode(true);
    var scripts = clone.querySelectorAll('script');
    for (var i = 0; i < scripts.length; i++) {
      scripts[i].remove();
    }
    var html = clone.outerHTML || '';
    return clampStr(html, BUDGET.htmlSnippetMaxLength);
  }

  function getSafeAttributes(el) {
    var attrs = {};
    for (var i = 0; i < el.attributes.length; i++) {
      var attr = el.attributes[i];
      var name = attr.name.toLowerCase();
      var isAria = name.indexOf('aria-') === 0;
      if (!SAFE_ATTRS.has(name) && !isAria) continue;
      var value = attr.value;
      if (containsSecret(value)) {
        attrs[name] = '[redacted]';
      } else if ((name === 'href' || name === 'src' || name === 'action') && value) {
        attrs[name] = sanitizeUrl(value);
      } else if (name === 'class') {
        attrs[name] = clampStr(value, 200);
      } else {
        attrs[name] = value;
      }
    }
    return attrs;
  }

  // Avoid splitting huge page-controlled aria-labelledby values into an unbounded array.
  function getAriaLabelledByIds(value) {
    var ids = [];
    var tokenStart = -1;
    for (var index = 0; index <= value.length; index++) {
      var isEnd = index === value.length;
      if (!isEnd && !isAriaLabelledBySeparator(value.charCodeAt(index))) {
        if (tokenStart === -1) tokenStart = index;
        continue;
      }
      if (tokenStart !== -1) {
        ids.push(value.slice(tokenStart, index));
        tokenStart = -1;
        if (ids.length >= 32) break;
      }
    }
    return ids;
  }

  function isAriaLabelledBySeparator(code) {
    return code === 32 ||
      (code >= 9 && code <= 13) ||
      code === 160 ||
      code === 5760 ||
      (code >= 8192 && code <= 8202) ||
      code === 8232 ||
      code === 8233 ||
      code === 8239 ||
      code === 8287 ||
      code === 12288 ||
      code === 65279;
  }

  function getAccessibility(el) {
    var role = el.getAttribute('role') || el.tagName.toLowerCase();
    var ariaLabel = el.getAttribute('aria-label') || null;
    var ariaLabelledBy = el.getAttribute('aria-labelledby') || null;
    var accessibleName = null;
    if (ariaLabel) {
      accessibleName = ariaLabel;
    } else if (ariaLabelledBy) {
      var parts = getAriaLabelledByIds(ariaLabelledBy);
      var names = [];
      var doc = pickerFrameDom.ownerDocument(el) || document;
      for (var i = 0; i < parts.length; i++) {
        var ref = doc.getElementById(parts[i]);
        if (ref) names.push(getBoundedText(ref, 100));
      }
      if (names.length) accessibleName = names.join(' ');
    } else {
      var tag = el.tagName.toLowerCase();
      if (tag === 'button' || tag === 'a' || tag === 'label') {
        accessibleName = getBoundedText(el, 100);
      } else if (el.getAttribute('title')) {
        accessibleName = el.getAttribute('title');
      } else if (el.getAttribute('alt')) {
        accessibleName = el.getAttribute('alt');
      }
    }
    return {
      role: role,
      accessibleName: accessibleName,
      ariaLabel: ariaLabel,
      ariaLabelledBy: ariaLabelledBy
    };
  }

  function getComputedStyleSubset(el) {
    var doc = pickerFrameDom.ownerDocument(el) || document;
    var cs = (doc.defaultView || window).getComputedStyle(el);
    var result = {};
    for (var i = 0; i < STYLE_PROPS.length; i++) {
      result[STYLE_PROPS[i]] = cs.getPropertyValue(
        STYLE_PROPS[i].replace(/[A-Z]/g, function(m) { return '-' + m.toLowerCase(); })
      ) || '';
    }
    return result;
  }

  function cssEscape(value) {
    if (window.CSS && typeof window.CSS.escape === 'function') {
      return window.CSS.escape(value);
    }
    return String(value).replace(/[^a-zA-Z0-9_-]/g, function(ch) {
      return '\\' + ch;
    });
  }

  function looksHashy(value) {
    return /^[A-Za-z0-9_-]{12,}$/.test(value) && /\d/.test(value) && /[A-Z]/.test(value);
  }

  function getStableClasses(el, maxCount) {
    if (!el.classList) return [];
    var result = [];
    for (var i = 0; i < el.classList.length && result.length < maxCount; i++) {
      var cls = el.classList[i];
      if (!cls || cls.length > 60 || containsSecret(cls)) continue;
      if (/^css-[a-z0-9]+$/i.test(cls) || looksHashy(cls)) continue;
      result.push(cls);
    }
    return result;
  }

  function buildSelectorPart(el) {
    var tag = el.tagName.toLowerCase();
    var id = el.id;
    if (id && !containsSecret(id)) {
      return tag + '#' + cssEscape(id);
    }
    var classes = getStableClasses(el, 2);
    if (classes.length > 0) {
      return tag + classes.map(function(cls) { return '.' + cssEscape(cls); }).join('');
    }
    return tag;
  }

  function isUniqueSelector(doc, selector) {
    try {
      return doc.querySelectorAll(selector).length === 1;
    } catch(e) {
      return false;
    }
  }

  function getNthOfTypeSuffix(current) {
    var tag = current.tagName;
    var index = 1;
    var sibling = current.previousElementSibling;
    while (sibling) {
      if (sibling.tagName === tag) index++;
      sibling = sibling.previousElementSibling;
    }
    if (index > 1) return ':nth-of-type(' + index + ')';

    sibling = current.nextElementSibling;
    while (sibling) {
      if (sibling.tagName === tag) return ':nth-of-type(1)';
      sibling = sibling.nextElementSibling;
    }
    return '';
  }

  function buildSelector(el) {
    var parts = [];
    var current = el;
    var doc = pickerFrameDom.ownerDocument(el) || document;
    while (current && current.nodeType === Node.ELEMENT_NODE && current !== doc.body && parts.length < 10) {
      var part = buildSelectorPart(current);
      var parent = pickerFrameDom.parentElement(current);
      if (parent && !isUniqueSelector(doc, parts.concat([part]).reverse().join(' > '))) {
        part += getNthOfTypeSuffix(current);
      }
      parts.unshift(part);
      var selector = parts.join(' > ');
      if (isUniqueSelector(doc, selector)) {
        return clampStr(selector, BUDGET.selectorMaxLength);
      }
      current = parent;
    }
    return clampStr(parts.join(' > ') || el.tagName.toLowerCase(), BUDGET.selectorMaxLength);
  }

  function buildReadablePath(el) {
    var parts = [];
    var current = el;
    var root = (pickerFrameDom.ownerDocument(el) || document).documentElement;
    while (current && current !== root && parts.length < 6) {
      var tag = current.tagName.toLowerCase();
      if (tag === 'html' || tag === 'body') break;
      var label = tag;
      var aria = current.getAttribute('aria-label');
      var role = current.getAttribute('role');
      var stableClasses = getStableClasses(current, 1);
      if (current.id && !containsSecret(current.id)) {
        label = '#' + cssEscape(current.id);
      } else if (aria && !containsSecret(aria)) {
        label = tag + '[aria-label="' + clampStr(aria, 40).replace(/"/g, '\\"') + '"]';
      } else if (role && !containsSecret(role)) {
        label = tag + '[role="' + clampStr(role, 30).replace(/"/g, '\\"') + '"]';
      } else if (stableClasses.length > 0) {
        label = '.' + cssEscape(stableClasses[0]);
      }
      parts.unshift(label);
      current = pickerFrameDom.parentElement(current);
    }
    return clampStr(parts.join(' > '), BUDGET.pathMaxLength);
  }

  function buildFullPath(el) {
    var parts = [];
    var current = el;
    var root = (pickerFrameDom.ownerDocument(el) || document).documentElement;
    while (current && current.nodeType === Node.ELEMENT_NODE && current !== root && parts.length < 20) {
      parts.unshift(buildSelectorPart(current));
      current = pickerFrameDom.parentElement(current);
    }
    return clampStr(parts.join(' > '), BUDGET.pathMaxLength);
  }

  function getNearbyText(el) {
    var results = [];
    var parent = pickerFrameDom.parentElement(el);
    if (!parent) return results;

    function addSiblingText(sibling) {
      if (!sibling) return;
      var text = getBoundedText(sibling, BUDGET.nearbyTextEntryMaxLength);
      if (text) {
        results.push(clampStr(text, BUDGET.nearbyTextEntryMaxLength));
      }
    }

    var inspected = 0;
    var previous = el.previousElementSibling;
    var next = el.nextElementSibling;
    while (
      results.length < BUDGET.nearbyTextMaxEntries &&
      inspected < NEARBY_ELEMENT_SCAN_LIMIT &&
      (previous || next)
    ) {
      if (previous) {
        var previousSibling = previous;
        previous = previous.previousElementSibling;
        inspected++;
        addSiblingText(previousSibling);
      }
      if (
        next &&
        results.length < BUDGET.nearbyTextMaxEntries &&
        inspected < NEARBY_ELEMENT_SCAN_LIMIT
      ) {
        var nextSibling = next;
        next = next.nextElementSibling;
        inspected++;
        addSiblingText(nextSibling);
      }
    }
    return results;
  }

  function getAncestorPath(el) {
    var path = [];
    var current = pickerFrameDom.parentElement(el);
    var root = (pickerFrameDom.ownerDocument(el) || document).documentElement;
    while (current && current !== root && path.length < BUDGET.ancestorPathMaxEntries) {
      var tag = current.tagName.toLowerCase();
      var role = current.getAttribute('role');
      path.push(role ? tag + '[role=' + role + ']' : tag);
      current = pickerFrameDom.parentElement(current);
    }
    return path;
  }

  function getNearbyElements(el) {
    var parent = pickerFrameDom.parentElement(el);
    if (!parent) return [];
    var result = [];

    function addSibling(sibling) {
      if (!sibling) return;
      if (sibling === el) return;
      var rect = sibling.getBoundingClientRect();
      if (rect.width === 0 && rect.height === 0) return;
      var label = sibling.tagName.toLowerCase();
      var stableClasses = getStableClasses(sibling, 1);
      if (stableClasses.length > 0) label += '.' + stableClasses[0];
      var text = getBoundedText(sibling, 50);
      if (text) label += ' "' + clampStr(text, 50) + '"';
      result.push(clampStr(label, BUDGET.nearbyElementMaxLength));
    }
    var inspected = 0;
    var previous = el.previousElementSibling;
    var next = el.nextElementSibling;
    while (
      result.length < BUDGET.nearbyElementsMaxEntries &&
      inspected < NEARBY_ELEMENT_SCAN_LIMIT &&
      (previous || next)
    ) {
      if (previous) {
        var previousSibling = previous;
        previous = previous.previousElementSibling;
        inspected++;
        addSibling(previousSibling);
      }
      if (
        next &&
        result.length < BUDGET.nearbyElementsMaxEntries &&
        inspected < NEARBY_ELEMENT_SCAN_LIMIT
      ) {
        var nextSibling = next;
        next = next.nextElementSibling;
        inspected++;
        addSibling(nextSibling);
      }
    }
    return result;
  }

  function isElementFixed(el) {
    var current = el;
    while (current && current !== document.body) {
      var position = window.getComputedStyle(current).position;
      if (position === 'fixed' || position === 'sticky') return true;
      // Cross into the host so a fixed web component still counts for elements inside it.
      current = composedParent(current);
    }
    return false;
  }

  function getFiberFromElement(el) {
    var keys = Object.keys(el);
    for (var i = 0; i < keys.length; i++) {
      if (keys[i].indexOf('__reactFiber$') === 0 || keys[i].indexOf('__reactInternalInstance$') === 0) {
        try {
          return el[keys[i]] || null;
        } catch (e) {
          return null;
        }
      }
    }
    return null;
  }

  function getComponentNameFromFiber(fiber) {
    if (!fiber) return null;
    var type = fiber.type || fiber.elementType;
    if (!type || typeof type === 'string') return null;
    if (type.displayName || type.name) return type.displayName || type.name;
    if (type.render && (type.render.displayName || type.render.name)) {
      return type.render.displayName || type.render.name;
    }
    if (type.type && (type.type.displayName || type.type.name)) {
      return type.type.displayName || type.type.name;
    }
    return null;
  }

  function shouldSkipReactName(name) {
    if (!name || name.length <= 2) return true;
    return /^(Fragment|Root|Routes|Route|Outlet|Provider|Consumer|Profiler|Suspense)$/.test(name) ||
      /(?:Boundary|BoundaryHandler|Router|Provider|Consumer|Context|Wrapper)$/.test(name) ||
      /^(Inner|Outer|Client|Server|RSC|Dev|React|Hot)/.test(name);
  }

  function cleanSourcePath(path) {
    if (!path) return '';
    return String(path)
      .replace(/[?#].*$/, '')
      .replace(/^turbopack:\/\/\/\[project\]\//, '')
      .replace(/^webpack-internal:\/\/\/\.\//, '')
      .replace(/^webpack-internal:\/\/\//, '')
      .replace(/^webpack:\/\/\/\.\//, '')
      .replace(/^webpack:\/\/\//, '')
      .replace(/^turbopack:\/\/\//, '')
      .replace(/^https?:\/\/[^/]+\//, '')
      .replace(/^file:\/\/\//, '/')
      .replace(/^\([^)]+\)\/\.\//, '')
      .replace(/^\.\//, '');
  }

  function getReactMetadata(el) {
    try {
      var fiber = getFiberFromElement(el);
      var components = [];
      var sourceFile = null;
      var depth = 0;
      while (fiber && depth < 35) {
        var name = getComponentNameFromFiber(fiber);
        if (name && !shouldSkipReactName(name) && components.indexOf(name) === -1 && components.length < 6) {
          components.push(name);
        }
        var source = fiber._debugSource || (fiber._debugOwner && fiber._debugOwner._debugSource);
        if (!sourceFile && source && source.fileName && source.lineNumber) {
          sourceFile = cleanSourcePath(source.fileName) + ':' + source.lineNumber +
            (source.columnNumber !== undefined ? ':' + source.columnNumber : '');
          if (containsSecret(sourceFile)) {
            sourceFile = null;
          }
        }
        fiber = fiber.return;
        depth++;
      }
      return {
        reactComponents: components.length > 0
          ? clampStr(components.slice().reverse().map(function(c) { return '<' + c + '>'; }).join(' '), BUDGET.reactComponentsMaxLength)
          : null,
        sourceFile: sourceFile ? clampStr(sourceFile, BUDGET.sourceFileMaxLength) : null
      };
    } catch (e) {
      return { reactComponents: null, sourceFile: null };
    }
  }

  function buildScopedFrameSelector(frame) {
    var parts = [];
    for (var current = frame; current; ) {
      parts.unshift(buildSelector(current));
      var root = current.getRootNode ? current.getRootNode() : null;
      current = root && root.nodeType === 11 && root.host ? root.host : null;
    }
    return parts.join(' \u2192 ');
  }

  function extractPayload(el) {
    var rect = pickerFrameDom.rect(el, document);
    if (!rect) throw new Error('Element is outside the picker viewport');
    var doc = pickerFrameDom.ownerDocument(el) || document;
    var frames = pickerFrameDom.framesTo(doc, document) || [];
    var outerFrame = frames[frames.length - 1];
    var framePath = frames.slice().reverse().map(buildScopedFrameSelector);
    var readablePath = buildReadablePath(el);
    var rawFullPath = buildFullPath(el);
    var elementPath = (readablePath ? framePath.concat(readablePath) : framePath).join(' \u2192 ');
    var fullPath = (rawFullPath ? framePath.concat(rawFullPath) : framePath).join(' \u2192 ');
    var react = getReactMetadata(el);
    return {
      page: {
        sanitizedUrl: sanitizeUrl(window.location.href),
        title: document.title || '',
        viewportWidth: window.innerWidth,
        viewportHeight: window.innerHeight,
        scrollX: window.scrollX,
        scrollY: window.scrollY,
        devicePixelRatio: window.devicePixelRatio || 1,
        capturedAt: new Date().toISOString()
      },
      target: {
        tagName: el.tagName.toLowerCase(),
        selector: buildSelector(el),
        elementPath: clampStr(elementPath, BUDGET.pathMaxLength),
        fullPath: clampStr(fullPath, BUDGET.pathMaxLength),
        cssClasses: containsSecret(el.getAttribute('class') || '')
          ? '[redacted]'
          : clampStr(el.getAttribute('class') || '', BUDGET.cssClassesMaxLength),
        nearbyElements: getNearbyElements(el),
        selectedText: getSelectedText(doc) || null,
        isFixed: isElementFixed(outerFrame || el),
        reactComponents: react.reactComponents,
        sourceFile: react.sourceFile,
        textSnippet: getTextSnippet(el),
        htmlSnippet: getHtmlSnippet(el),
        attributes: getSafeAttributes(el),
        accessibility: getAccessibility(el),
        rectViewport: {
          x: rect.x,
          y: rect.y,
          width: rect.width,
          height: rect.height
        },
        rectPage: {
          x: rect.x + window.scrollX,
          y: rect.y + window.scrollY,
          width: rect.width,
          height: rect.height
        },
        computedStyles: getComputedStyleSubset(el)
      },
      nearbyText: getNearbyText(el),
      ancestorPath: getAncestorPath(el),
      screenshot: null
    };
  }

  // `grab-guest-dom-nav-script.ts`: from the element at the point to a parent, a child or a sibling.
  var NAV_SKIP_TAGS = { HTML: 1, BODY: 1, HEAD: 1, SCRIPT: 1, STYLE: 1, NOSCRIPT: 1, TEMPLATE: 1, LINK: 1, META: 1 };
  var navDescentHistory = [];

  function isSelectableNavEl(el) {
    if (!el || !pickerFrameDom.isConnected(el) || el.nodeType !== 1) return false;
    var tag = el.tagName ? el.tagName.toUpperCase() : '';
    if (NAV_SKIP_TAGS[tag]) return false;
    return !el.hasAttribute('data-orcxide-picker');
  }

  function hasVisibleNavBox(el) {
    try {
      var r = el.getBoundingClientRect();
      return r.width > 0 || r.height > 0;
    } catch (e) {
      return false;
    }
  }

  function findFirstSelectableChild(el) {
    var lists = [];
    var shadow = pickerFrameDom.shadowRoot(el);
    if (shadow && shadow.children && shadow.children.length > 0) lists.push(shadow.children);
    if (el.children) lists.push(el.children);
    var fallback = null;
    for (var l = 0; l < lists.length; l++) {
      for (var i = 0; i < lists[l].length; i++) {
        var child = lists[l][i];
        if (!isSelectableNavEl(child)) continue;
        if (!fallback) fallback = child;
        if (hasVisibleNavBox(child)) return child;
      }
    }
    return fallback;
  }

  function findSelectableSibling(el, dir) {
    var cursor = dir === 'l' ? el.previousElementSibling : el.nextElementSibling;
    var fallback = null;
    while (cursor) {
      if (isSelectableNavEl(cursor)) {
        if (!fallback) fallback = cursor;
        if (hasVisibleNavBox(cursor)) return cursor;
      }
      cursor = dir === 'l' ? cursor.previousElementSibling : cursor.nextElementSibling;
    }
    return fallback;
  }

  // One step: `u` to the parent, `d` to a child, `l` and `r` to a sibling.
  function stepDomNav(direction, base) {
    var next = null;
    if (direction === 'u') {
      var parent = composedParent(base);
      while (parent && !isSelectableNavEl(parent)) {
        var parentDoc = pickerFrameDom.ownerDocument(parent);
        if (parentDoc && (parent === parentDoc.body || parent === parentDoc.documentElement)) {
          parent = null;
          break;
        }
        parent = composedParent(parent);
      }
      if (parent) {
        if (navDescentHistory.length >= 64) navDescentHistory.shift();
        navDescentHistory.push(base);
        next = parent;
      }
    } else if (direction === 'd') {
      while (navDescentHistory.length > 0) {
        var remembered = navDescentHistory.pop();
        if (isSelectableNavEl(remembered) && composedParent(remembered) === base) {
          next = remembered;
          break;
        }
      }
      if (!next) next = findFirstSelectableChild(base);
    } else {
      next = findSelectableSibling(base, direction);
      if (next) navDescentHistory = [];
    }
    return next || base;
  }

  var element = pickerFrameDom.hit(document, x, y);
  if (!element) return null;
  for (var step = 0; step < (steps || '').length; step++) element = stepDomNav(steps[step], element);
  var payload = extractPayload(element);
  // What was typed into a field for a secret is not told, also where the markup holds it.
  if (element.matches('input[type=password]') || element.querySelector('input[type=password][value]')) {
    payload.target.htmlSnippet = '<input type=password>';
  }
  return JSON.stringify(payload);
}
