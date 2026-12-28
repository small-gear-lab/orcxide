//! The clock of Memory Saver, which runs while the window does.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gpui_kit::*;

use super::Workbench;
use crate::browser::memory::{self, Keeper, Policy};
use crate::workbench::Overlay;

/// How often the tabs are looked at.
const TICK: Duration = Duration::from_secs(30);

#[derive(Clone, Default)]
pub(super) struct Watching {
    keeper: Arc<Mutex<Keeper>>,
    /// The profile whose tabs the window shows.
    viewed: Arc<Mutex<PathBuf>>,
}

impl Watching {
    /// Watch the tab `tab`, which the window shows.
    pub(super) fn to(&self, profile: &Path, tab: &str) {
        profile.clone_into(&mut self.viewed.lock().unwrap_or_else(PoisonError::into_inner));
        let mut keeper = self.keeper.lock().unwrap_or_else(PoisonError::into_inner);
        keeper.watch(profile, tab);
    }
}

impl Workbench {
    pub(in crate::workbench) fn start_memory_saver(cx: &Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let Ok(tick) = this.update(cx, |this, cx| this.memory_tick(cx)) else {
                    break;
                };
                let Some(tick) = tick else {
                    continue;
                };
                let gone = tick.await;
                if this
                    .update(cx, |this, _| this.browser.listening.drop_of(&gone))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Look at the tabs of every browser that runs; the tabs that were unloaded are given back.
    fn memory_tick(&self, cx: &Context<Self>) -> Option<Task<Vec<String>>> {
        // Settings that cannot be read unload nothing.
        let config = self.browser_config().ok()?;
        let policy = Policy::of(config.memory_saver, config.memory_saver_hours);
        if !policy.enabled {
            return None;
        }
        let roots = match &self.settings.profiles.roots {
            Some((root, others)) => Ok((root.clone(), others.clone())),
            None => crate::browser::profile_roots(config.program.as_deref()),
        };
        let (root, others) = roots.ok()?;
        let watching = self.browser.listening.memory.clone();
        let shown = (self.overlay == Some(Overlay::Browser)).then(|| self.browser.shown.clone());
        let now = cx.background_executor().now();
        Some(cx.background_spawn(async move {
            let viewed = watching
                .viewed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let critical = memory::memory_critical();
            let mut keeper = watching
                .keeper
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let mut gone = Vec::new();
            for profile in std::iter::once(root)
                .chain(others)
                .flat_map(|root| memory::running(&root))
            {
                let visible = shown.as_deref().filter(|_| profile == viewed);
                gone.extend(keeper.tick(now, &profile, visible, policy, critical));
            }
            gone
        }))
    }

    /// Whether the page of the tab that is shown was unloaded.
    pub(super) fn shown_is_unloaded(&self) -> bool {
        let viewed = &self.browser.listening.memory.viewed;
        let viewed = viewed.lock().unwrap_or_else(PoisonError::into_inner);
        memory::unloaded(&viewed).contains_key(&self.browser.shown)
    }
}
