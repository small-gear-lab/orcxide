// Ported from Orca (https://github.com/stablyai/orca) at commit 7873f6ff7468:
// src/preload/browser/edit-protection/browser-guest-edit-protection.ts.
// Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
//
// Runs in a world of its own in every frame: it remembers that something was typed, and says, when asked, what of the
// document would be lost with it.
(() => {
  if (globalThis.__orcxideGuard) {
    return;
  }
  const probe = 'orcxide-guard-' + Math.random().toString(36).slice(2);
  let dirty = false;
  let alive = false;
  const onProbe = () => {
    alive = true;
  };
  const edited = () => {
    dirty = true;
  };
  const listen = () => {
    addEventListener(probe, onProbe, true);
    addEventListener('input', edited, true);
    addEventListener('change', edited, true);
  };
  listen();
  // What was typed before anything listened differs from what the document gave.
  const changed = (field) => {
    if (field.tagName === 'SELECT') {
      const options = [...field.options];
      return options.some((option) => option.defaultSelected)
        ? options.some((option) => option.selected !== option.defaultSelected)
        : field.selectedIndex > 0;
    }
    if (field.type === 'checkbox' || field.type === 'radio') {
      return field.checked !== field.defaultChecked;
    }
    if (field.type === 'file') {
      return field.files.length > 0;
    }
    return field.value !== field.defaultValue;
  };
  if ([...document.querySelectorAll('input, textarea, select')].some(changed)) {
    dirty = true;
  }
  const granted = async (name) => {
    try {
      return (await navigator.permissions.query({ name })).state === 'granted';
    } catch {
      return false;
    }
  };
  globalThis.__orcxideGuard = async () => {
    // document.open() takes the listeners away without a new document.
    alive = false;
    dispatchEvent(new Event(probe));
    if (!alive) {
      dirty = true;
      listen();
    }
    return {
      edits: dirty,
      loading: document.readyState !== 'complete',
      url: location.href,
      pdf: document.contentType === 'application/pdf',
      pictureInPicture: Boolean(
        document.pictureInPictureElement ||
          (globalThis.documentPictureInPicture && globalThis.documentPictureInPicture.window)
      ),
      audio: [...document.querySelectorAll('audio, video')].some(
        (media) => !media.paused && !media.ended && !media.muted && media.volume > 0
      ),
      capture: (await granted('camera')) || (await granted('microphone')),
      notifications: globalThis.Notification?.permission === 'granted',
    };
  };
})();
