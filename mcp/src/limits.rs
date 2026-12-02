use crate::error::{ToolError, ToolResult};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub const LIGHT_PERMITS: usize = 24;
pub const HEAVY_PERMITS: usize = 6;
pub const BLAST_PERMITS: usize = 2;
/// Permits for blast_status and blast_results, which wait on HTTP and must never hold a chado permit.
pub const BLAST_POLL_PERMITS: usize = 8;
/// Permits for the wiki tools, which wait on HTTP and must never hold a chado permit.
pub const WIKI_PERMITS: usize = 4;
/// Slow requests to website search forms must leave database queries free to run.
pub const WEBSITE_PERMITS: usize = 4;
pub const MAX_JSON_BYTES: usize = 256 * 1024;
pub const MAX_FASTA_BYTES: usize = 512 * 1024;
pub const MAX_ROWS: i64 = 1000;
pub const DEFAULT_LIMIT: u32 = 25;
pub const MAX_LIMIT: u32 = 100;
pub const MAX_BATCH: usize = 500;
pub const POOL_WAIT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct Limits {
    light: Arc<Semaphore>,
    heavy: Arc<Semaphore>,
    blast: Arc<Semaphore>,
    blast_poll: Arc<Semaphore>,
    wiki: Arc<Semaphore>,
    website: Arc<Semaphore>,
    interaction_network: Arc<Semaphore>,
    discovery: Arc<Semaphore>,
}

impl Limits {
    pub fn new() -> Self {
        Self {
            light: Arc::new(Semaphore::new(LIGHT_PERMITS)),
            heavy: Arc::new(Semaphore::new(HEAVY_PERMITS)),
            blast: Arc::new(Semaphore::new(BLAST_PERMITS)),
            blast_poll: Arc::new(Semaphore::new(BLAST_POLL_PERMITS)),
            wiki: Arc::new(Semaphore::new(WIKI_PERMITS)),
            website: Arc::new(Semaphore::new(WEBSITE_PERMITS)),
            // Match the single read-only SQLite network connection.
            interaction_network: Arc::new(Semaphore::new(1)),
            // Match the single in-process ONNX inference session mutex so concurrent
            // find_capabilities calls cannot saturate Tokio's blocking thread pool.
            discovery: Arc::new(Semaphore::new(1)),
        }
    }
    pub async fn light(&self, tool: &'static str) -> ToolResult<OwnedSemaphorePermit> {
        acquire(&self.light, tool).await
    }
    pub async fn heavy(&self, tool: &'static str) -> ToolResult<OwnedSemaphorePermit> {
        acquire(&self.heavy, tool).await
    }
    pub async fn blast(&self, tool: &'static str) -> ToolResult<OwnedSemaphorePermit> {
        acquire(&self.blast, tool).await
    }
    pub async fn blast_poll(&self, tool: &'static str) -> ToolResult<OwnedSemaphorePermit> {
        acquire(&self.blast_poll, tool).await
    }
    pub async fn wiki(&self, tool: &'static str) -> ToolResult<OwnedSemaphorePermit> {
        acquire(&self.wiki, tool).await
    }
    pub async fn website(&self, tool: &'static str) -> ToolResult<OwnedSemaphorePermit> {
        acquire(&self.website, tool).await
    }
    pub async fn interaction_network(
        &self,
        tool: &'static str,
    ) -> ToolResult<OwnedSemaphorePermit> {
        acquire(&self.interaction_network, tool).await
    }
    pub async fn discovery(&self, tool: &'static str) -> ToolResult<OwnedSemaphorePermit> {
        acquire(&self.discovery, tool).await
    }
    /// (light, heavy, blast, blast_poll, wiki) permits currently free.
    pub fn available(&self) -> (usize, usize, usize, usize, usize) {
        (
            self.light.available_permits(),
            self.heavy.available_permits(),
            self.blast.available_permits(),
            self.blast_poll.available_permits(),
            self.wiki.available_permits(),
        )
    }
}

/// Wait at most POOL_WAIT for a permit; a saturated server answers busy instead of queueing forever.
async fn acquire(sem: &Arc<Semaphore>, tool: &'static str) -> ToolResult<OwnedSemaphorePermit> {
    match tokio::time::timeout(POOL_WAIT, sem.clone().acquire_owned()).await {
        Ok(Ok(permit)) => Ok(permit),
        Ok(Err(_)) | Err(_) => {
            tracing::warn!(tool, "no permit within {:?}", POOL_WAIT);
            Err(ToolError::BackendUnavailable {
                tool,
                message: "server busy; try again shortly".into(),
            })
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new()
    }
}

/// Clamp a caller-supplied limit into [1, MAX_LIMIT], defaulting when absent.
pub fn clamp_limit(limit: Option<u32>) -> i64 {
    i64::from(limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn light_permits_independent_of_heavy() {
        let l = Limits::new();
        let mut held = Vec::new();
        for _ in 0..HEAVY_PERMITS {
            held.push(l.heavy("t").await.unwrap());
        }
        assert_eq!(
            l.available(),
            (
                LIGHT_PERMITS,
                0,
                BLAST_PERMITS,
                BLAST_POLL_PERMITS,
                WIKI_PERMITS
            )
        );
        let got = tokio::time::timeout(Duration::from_millis(50), l.light("t")).await;
        assert!(
            got.is_ok_and(|p| p.is_ok()),
            "light permit must not block when heavy is exhausted"
        );
        let _poll = l.blast_poll("blast_status").await.unwrap();
        let _submit = l.blast("blast_submit").await.unwrap();
        assert_eq!(
            l.available(),
            (
                LIGHT_PERMITS,
                0,
                BLAST_PERMITS - 1,
                BLAST_POLL_PERMITS - 1,
                WIKI_PERMITS
            ),
            "blast and blast_poll are separate pools"
        );
        let _wiki = l.wiki("get_wiki_page").await.unwrap();
        assert_eq!(
            l.available(),
            (
                LIGHT_PERMITS,
                0,
                BLAST_PERMITS - 1,
                BLAST_POLL_PERMITS - 1,
                WIKI_PERMITS - 1
            ),
            "the wiki pool is separate from the chado and BLAST pools"
        );
    }
    #[tokio::test(start_paused = true)]
    async fn exhausted_semaphore_returns_busy_after_pool_wait() {
        let l = Limits::new();
        let mut held = Vec::new();
        for _ in 0..BLAST_PERMITS {
            held.push(l.blast("blast_submit").await.unwrap());
        }
        let started = tokio::time::Instant::now();
        let e = l.blast("blast_submit").await.unwrap_err();
        assert_eq!(e.code(), "backend_unavailable");
        assert!(e.to_string().contains("server busy"));
        let waited = started.elapsed();
        assert!(
            waited >= POOL_WAIT && waited < POOL_WAIT + Duration::from_secs(1),
            "waited {waited:?}"
        );
        drop(held);
        assert!(l.blast("blast_submit").await.is_ok());
    }
    #[tokio::test(start_paused = true)]
    async fn wiki_permit_times_out_after_pool_wait() {
        let l = Limits::new();
        let mut held = Vec::new();
        for _ in 0..WIKI_PERMITS {
            held.push(l.wiki("search_wiki").await.unwrap());
        }
        let started = tokio::time::Instant::now();
        let e = l.wiki("search_wiki").await.unwrap_err();
        assert_eq!(e.code(), "backend_unavailable");
        assert!(e.to_string().starts_with("search_wiki: server busy"), "{e}");
        let waited = started.elapsed();
        assert!(
            waited >= POOL_WAIT && waited < POOL_WAIT + Duration::from_secs(1),
            "waited {waited:?}"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(10), l.light("search"))
                .await
                .is_ok_and(|p| p.is_ok()),
            "an exhausted wiki pool leaves chado permits free"
        );
        drop(held);
        assert!(l.wiki("search_wiki").await.is_ok());
    }
    #[tokio::test(start_paused = true)]
    async fn slow_website_requests_leave_database_permits_free() {
        let limits = Limits::new();
        let mut held = Vec::new();
        for _ in 0..WEBSITE_PERMITS {
            held.push(limits.website("search_homologs").await.unwrap());
        }
        assert!(limits.website("search_homologs").await.is_err());
        assert!(limits.heavy("batch_download").await.is_ok());
    }
    #[test]
    fn clamp() {
        assert_eq!(clamp_limit(None), 25);
        assert_eq!(clamp_limit(Some(0)), 1);
        assert_eq!(clamp_limit(Some(5000)), 100);
    }
}
