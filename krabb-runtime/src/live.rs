//! Calls, restarts, and tracks running plugins and the registry that holds them.

use super::*;

impl Live {
    /// Calls the plugin within LIMIT, counted from when the call is sent rather than while it
    /// waits behind another caller. A call that runs out on a one-call plugin restarts it under
    /// the lock it already holds, so its late answer is never read as the reply to a later call.
    pub(crate) async fn call_within(
        &self,
        request: Request,
        limit: std::time::Duration,
    ) -> Option<krabb_core::Result<Response>> {
        let mut slot = self.process.lock().await;

        let Some(process) = slot.as_mut() else {
            return Some(Err(krabb_core::Error::Protocol("Plugin is stopped.".into())));
        };

        let request = messaging::prepare(request, &process.hello.formats);
        let outcome = tokio::time::timeout(limit, process.call(request)).await;

        match outcome {
            Ok(result) => Some(result),

            // A plugin running calls in parallel keeps late replies apart by call, and others
            // may be running, so only a one-call plugin restarts to drop the late answer.
            Err(_) => {
                if process.parallel <= 1 && process.restart().await.is_ok() {
                    self.restarted();
                }

                None
            }
        }
    }

    pub(crate) fn new(process: impl Into<Process>) -> Self {
        let process = process.into();

        Self {
            hello: process.hello.clone(),
            approvals: process.approvals,
            typing: process.typing,
            process: Arc::new(AsyncMutex::new(Some(process))),
            turns: Arc::default(),
            restart_generation: Arc::new(watch::channel(0).0),
        }
    }

    /// The same slot under a new version, so callers holding this one reach the new process.
    pub(crate) fn successor(
        &self,
        hello: Hello,
        approvals: bool,
        typing: Option<typing::Indicator>,
    ) -> Self {
        Self {
            hello,
            approvals,
            typing,
            process: Arc::clone(&self.process),
            turns: Arc::clone(&self.turns),
            restart_generation: Arc::clone(&self.restart_generation),
        }
    }

    pub(crate) fn supports(&self, capability: Capability) -> bool {
        self.hello.capabilities.contains(&capability)
    }

    pub(crate) fn restart_generation(&self) -> u64 {
        *self.restart_generation.borrow()
    }

    /// Records an in-place restart and wakes whoever watches for one.
    pub(crate) fn restarted(&self) {
        self.restart_generation.send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    /// A subscription that wakes on the next in-place restart.
    pub(crate) fn restarts(&self) -> watch::Receiver<u64> {
        self.restart_generation.subscribe()
    }

    pub(crate) async fn call(&self, request: Request) -> krabb_core::Result<Response> {
        let mut slot = self.process.lock().await;
        let process = slot
            .as_mut()
            .ok_or_else(|| krabb_core::Error::Protocol("Plugin is stopped.".into()))?;

        // The running version's formats apply, since an update may have replaced it.
        let request = messaging::prepare(request, &process.hello.formats);

        process.call(request).await
    }

    pub(crate) async fn restart(&self) -> krabb_core::Result<()> {
        self.process
            .lock()
            .await
            .as_mut()
            .ok_or_else(|| krabb_core::Error::Protocol("Plugin is stopped.".into()))?
            .restart()
            .await?;

        self.restarted();
        Ok(())
    }

    pub(crate) async fn stop(&self) -> krabb_core::Result<()> {
        if let Some(process) = self.process.lock().await.take() {
            process.stop().await
        } else {
            Ok(())
        }
    }
}

impl Plugins {
    pub(crate) async fn get(&self, id: &str) -> Option<Arc<Live>> {
        self.items.read().await.get(id).cloned()
    }

    pub(crate) async fn insert(&self, plugin: Live) -> Option<Arc<Live>> {
        let old = self.items.write().await.insert(plugin.hello.id.clone(), Arc::new(plugin));

        self.touch();
        old
    }

    pub(crate) async fn remove(&self, id: &str) -> Option<Arc<Live>> {
        let plugin = self.items.write().await.remove(id);

        if plugin.is_some() {
            self.touch();
        }

        plugin
    }

    /// Wakes every waiter that subscribed before this change.
    pub(crate) fn touch(&self) {
        self.changed.send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    /// A subscription that wakes on the next change, taken before looking at the plugins.
    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub(crate) async fn find(&self, capability: Capability) -> Option<(String, Arc<Live>)> {
        if capability.composition() == krabb_core::Composition::Primary {
            return self.primary(capability).await;
        }

        self.items
            .read()
            .await
            .iter()
            .find(|(_, plugin)| plugin.hello.capabilities.contains(&capability))
            .map(|(id, plugin)| (id.clone(), Arc::clone(plugin)))
    }

    pub(crate) async fn all(&self) -> Vec<(String, Arc<Live>)> {
        self.items
            .read()
            .await
            .iter()
            .map(|(id, plugin)| (id.clone(), Arc::clone(plugin)))
            .collect()
    }
}
