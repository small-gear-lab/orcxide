// Scales a page down until it no longer overflows the width of its room, also as it changes; `false` gives it back
// its own zoom. A function of whether to fit, and of the site the page is to be of.
//
// Ported from Orca (https://github.com/stablyai/orca) at commit 544803b9c:
// src/main/browser/site-settings/display/browser-page-fit-width-script.ts.
// Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
(enabled, expectedSite) => {
  const KEY = '__orcxideFitWidth'
  if (enabled) {
    let site = null
    try {
      const u = new URL(location.href)
      if (u.protocol === 'file:') {
        u.search = ''
        u.hash = ''
        site = u.href
      } else if (u.protocol === 'http:' || u.protocol === 'https:') {
        site = u.hostname || null
      }
    } catch {}
    if (!site || site !== expectedSite) return
    if (window[KEY]?.refit()) return
  }
  window[KEY]?.stop()
  delete window[KEY]
  if (!enabled) return
  const root = document.documentElement
  if (!root?.style) return
  const ownZoom = root.style.getPropertyValue('zoom')
  const ownPriority = root.style.getPropertyPriority('zoom')
  const restoreOwnZoom = () => {
    if (ownZoom) {
      root.style.setProperty('zoom', ownZoom, ownPriority)
    } else {
      root.style.removeProperty('zoom')
    }
  }
  const rescaleScroll = (from, to, x, y) => {
    if ((x !== 0 || y !== 0) && to !== from) {
      window.scrollTo({
        left: (x * to) / from,
        top: (y * to) / from,
        behavior: 'instant'
      })
    }
  }
  let stopped = false
  let frame = 0
  // Why: measure at the page's own zoom in one task so refits do not paint unfitted.
  const fit = () => {
    if (stopped || !root.isConnected) return
    const applied = Number.parseFloat(getComputedStyle(root).zoom) || 1
    const { scrollX, scrollY } = window
    restoreOwnZoom()
    const base = Number.parseFloat(getComputedStyle(root).zoom) || 1
    const box = document.scrollingElement || root
    const { clientWidth, scrollWidth } = box
    // Why: a hidden pane measures zero width; its next resize refits.
    const ratio = clientWidth > 0 && scrollWidth > 0 ? clientWidth / scrollWidth : 1
    const zoom = ratio < 0.99 ? base * ratio : base
    if (zoom !== base) {
      root.style.setProperty('zoom', String(zoom), 'important')
    }
    // Why: scroll offsets scale with zoom; restore instantly before clamping or smooth-scroll interferes.
    rescaleScroll(applied, zoom, scrollX, scrollY)
  }
  const schedule = () => {
    if (!stopped && !frame) {
      frame = requestAnimationFrame(() => {
        frame = 0
        if (!stopped) fit()
      })
    }
  }
  const onVisibilityChange = () => {
    if (!document.hidden) schedule()
  }
  window.addEventListener('resize', schedule)
  window.addEventListener('load', schedule)
  document.addEventListener('visibilitychange', onVisibilityChange)
  // Why: fonts.ready cannot be unsubscribed, so stop() relies on the stopped flag.
  document.fonts?.ready.then(schedule, () => {})
  Object.defineProperty(window, KEY, {
    configurable: true,
    value: {
      refit: () => {
        if (stopped || !root.isConnected) return false
        fit()
        return true
      },
      stop: () => {
        stopped = true
        cancelAnimationFrame(frame)
        frame = 0
        window.removeEventListener('resize', schedule)
        window.removeEventListener('load', schedule)
        document.removeEventListener('visibilitychange', onVisibilityChange)
        const applied = Number.parseFloat(getComputedStyle(root).zoom) || 1
        const { scrollX, scrollY } = window
        restoreOwnZoom()
        const base = Number.parseFloat(getComputedStyle(root).zoom) || 1
        rescaleScroll(applied, base, scrollX, scrollY)
      }
    }
  })
  fit()
}
