//! Makes copies of the pictures that older versions of the app uploaded. New ones stay on the phones,
//! which shrink them with the same code, in `ai/src/photo.rs`.

use tokio::{
    sync::{Semaphore, SemaphorePermit},
    task::{JoinError, spawn_blocking},
};

pub use pinhole_ai::photo::{ImageError, for_model, large};

static DECODING: Semaphore = Semaphore::const_new(1);

/// The right to hold a photo in memory and decode it. Everything that decodes stored photos
/// waits for it, because only one fits into the server's memory.
pub struct Turn(#[expect(dead_code, reason = "held until it is dropped")] SemaphorePermit<'static>);

impl Turn {
    pub async fn wait() -> Self {
        #[expect(clippy::expect_used, reason = "nothing closes it")]
        Self(DECODING.acquire().await.expect("never closed"))
    }

    /// Does slow work on a thread of its own. The turn goes with it, because the work goes on when
    /// nobody waits for it any more.
    pub async fn run<T: Send + 'static>(
        self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<(T, Self), JoinError> {
        spawn_blocking(move || (work(), self)).await
    }
}
