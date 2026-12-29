// Ported from Orca (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/shared/native-chat/visuals/native-chat-visual-shell.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
(function () {
'use strict'
var cs = document.currentScript
if (cs) { cs.removeAttribute('nonce'); try { cs.nonce = '' } catch (_) {} }
var cspMeta = document.querySelector('meta[http-equiv="Content-Security-Policy"]')
if (cspMeta && cspMeta.parentNode) cspMeta.parentNode.removeChild(cspMeta)
var C = __CONSTANTS__
var host = window.parent
function send(message) {
  message.channel = C.channel
  try { host.postMessage(message, '*') } catch (_) {}
}
// Containment: a visual is a document, never a browsing context. The host also refuses navigation.
if (window.navigation && typeof window.navigation.addEventListener === 'function') {
  window.navigation.addEventListener('navigate', function (event) {
    if (!event.hashChange && event.cancelable) event.preventDefault()
  })
}
// Keep open configurable for visual declarations; the iframe sandbox blocks popups.
try { window.open = function () { return null } } catch (_) {}
// Remove WebRTC constructors from this window's top realm (isolated visuals also block child scripts via nonce CSP).
var rtcNames = ['RTCPeerConnection', 'webkitRTCPeerConnection', 'mozRTCPeerConnection']
for (var r = 0; r < rtcNames.length; r++) {
  try { Object.defineProperty(window, rtcNames[r], { value: undefined, writable: false, configurable: false }) } catch (_) {}
}
document.addEventListener('click', function (event) {
  var node = event.target
  while (node && node.nodeType !== 1) node = node.parentNode
  var anchor = node && node.closest ? node.closest('a[href]') : null
  if (!anchor) return
  var href = anchor.getAttribute('href') || ''
  if (href.charAt(0) === '#') return
  event.preventDefault()
  if (!event.isTrusted) return
  var url
  try { url = new URL(href, document.baseURI) } catch (_) { return }
  if (url.protocol === 'http:' || url.protocol === 'https:') send({ type: C.link, url: url.href })
}, true)
document.addEventListener('copy', function (event) {
  if (event.isTrusted) send({ type: C.copy, text: String(window.getSelection()).slice(0, 100000) })
}, true)
document.addEventListener('submit', function (event) { event.preventDefault() }, true)
// Only the host window may restyle the visual, or ask whether this document still runs the shell.
var themeStyle = document.getElementById('orcxide-visual-theme')
window.addEventListener('message', function (event) {
  var data = event.data
  if (event.source !== host || !data || data.channel !== C.channel) return
  if (data.type === C.ping) return send({ type: C.pong, id: data.id })
  if (data.type !== C.theme || typeof data.css !== 'string' || !themeStyle) return
  themeStyle.textContent = data.css
  document.documentElement.classList.toggle('dark', data.colorScheme === 'dark')
  measure(true)
})
function wheelCanLeaveVisual(event) {
  var path = event.composedPath()
  for (var i = 0; i < path.length; i++) {
    var node = path[i]
    if (node.nodeType !== 1) continue
    var style = window.getComputedStyle(node), overflow = style.overflowY
    if (node !== document.scrollingElement && overflow !== 'auto' && overflow !== 'scroll' && overflow !== 'overlay') continue
    if (style.overscrollBehaviorY === 'contain' || style.overscrollBehaviorY === 'none') return false
    if (overflow === 'hidden' || overflow === 'clip') continue
    var remaining = node.scrollHeight - node.clientHeight
    var top = /flex/.test(style.display) && style.flexDirection === 'column-reverse' ? -remaining : 0
    if (remaining > 0 && (event.deltaY < 0 ? node.scrollTop > top + 1 : node.scrollTop < top + remaining - 1)) return false
  }
  return true
}
window.addEventListener('wheel', function (event) {
  if (event.ctrlKey || !event.deltaY || !wheelCanLeaveVisual(event)) return
  setTimeout(function () {
    if (!event.defaultPrevented) send({ type: C.scroll, input: 'wheel', deltaY: event.deltaY })
  }, 0)
}, { capture: true, passive: true })
window.addEventListener('touchmove', function () { send({ type: C.scroll, input: 'touch' }) }, { capture: true, passive: true })
// The transcript never hears a press here; like a press on chat text, it makes the view the reader's.
window.addEventListener('pointerdown', function (event) { if (event.isTrusted) send({ type: C.scroll, input: 'press' }) }, { capture: true, passive: true })
// Promote inlined data:/blob: lazy images so below-fold stacked images decode without scrolling.
function promoteEagerImages() {
  var imgs = document.querySelectorAll('img[loading]')
  for (var i = 0; i < imgs.length; i++) {
    var img = imgs[i], src = (img.getAttribute('src') || '').trim(), srcset = img.getAttribute('srcset') || ''
    if (/^(?:data|blob):/i.test(src) || /(?:^|[\s,])(?:data|blob):/i.test(srcset)) { img.loading = 'eager'; img.removeAttribute('loading') }
  }
}
// Height: report the document's own height whenever layout changes; the host fits the frame.
var reported = -1, pending = false
function measure(force) {
  pending = false
  promoteEagerImages()
  if (window.innerWidth === 0) return window.addEventListener('resize', schedule, { once: true })
  var docEl = document.documentElement, body = document.body, height = docEl.getBoundingClientRect().height
  // Handle html { height: 100% } overflow without looping on a viewport-height body's own padding/border/margin.
  if (docEl.scrollHeight > docEl.clientHeight) {
    var skip = false
    if (body) {
      var bs = window.getComputedStyle(body), box = body.getBoundingClientRect().height
      var chrome = (parseFloat(bs.paddingTop) || 0) + (parseFloat(bs.paddingBottom) || 0) + (parseFloat(bs.borderTopWidth) || 0) + (parseFloat(bs.borderBottomWidth) || 0)
      var margin = (parseFloat(bs.marginTop) || 0) + (parseFloat(bs.marginBottom) || 0)
      skip = (chrome > 0 || margin > 0) && Math.abs((bs.boxSizing === 'border-box' ? box : box - chrome) - docEl.clientHeight) <= 1 && docEl.scrollHeight <= box + margin + 1
    }
    if (!skip) height = Math.max(height, docEl.scrollHeight)
  }
  if (body && body.scrollHeight > body.clientHeight) height = Math.max(height, body.getBoundingClientRect().height + (body.scrollHeight - body.clientHeight))
  height = Math.ceil(height)
  if (height > C.maxHeight) docEl.classList.add('orcxide-visual-capped')
  if ((force === true || height !== reported) && height > 0) { reported = height; send({ type: C.size, height: height }) }
}
function schedule() {
  if (pending) return
  pending = true
  if (typeof requestAnimationFrame === 'function') requestAnimationFrame(function () { measure(false) })
  else setTimeout(function () { measure(false) }, 16)
}
if (typeof ResizeObserver === 'function') {
  var observer = new ResizeObserver(schedule)
  observer.observe(document.documentElement)
  document.addEventListener('DOMContentLoaded', function () { if (document.body) observer.observe(document.body) })
}
// Content that overflows a fixed-size body changes no observed box, so watch the content too.
if (typeof MutationObserver === 'function') {
  document.addEventListener('DOMContentLoaded', function () { if (document.body) new MutationObserver(schedule).observe(document.body, { childList: true, subtree: true, characterData: true, attributes: true }) })
}
document.addEventListener('load', schedule, true)
document.addEventListener('error', schedule, true)
document.addEventListener('DOMContentLoaded', schedule)
window.addEventListener('load', schedule)
if (document.fonts && document.fonts.ready) document.fonts.ready.then(schedule)
})()
