//! Receives a photo, and refuses one that is too large as early as possible.

use std::{sync::Arc, time::Duration};

use axum::{
    body::Body,
    http::{HeaderMap, StatusCode, header},
};
use http_body_util::BodyExt;
use pinhole_api::{MAX_PHOTO_BYTES, PHOTO_TOO_LARGE};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::timeout,
};

use super::error::Problem;
use crate::images::{self, ImageError};

/// What all uploads together may keep in memory: three of the largest photos, or a dozen usual ones.
/// Others wait, and their bytes stay on the way.
const ROOM: usize = 3 * MAX_PHOTO_BYTES;
/// The phone gives up after this time as well.
const LONGEST: Duration = Duration::from_secs(300);
/// Without a connection, nothing arrives any more, and the room is free for others.
const STALLED: Duration = Duration::from_secs(30);
/// After this much, the header of a photo is nearly always complete.
const HEADER: usize = 256 * 1024;
/// How much more is read after a refusal, so that the phone gets the answer.
const DISCARD: usize = 4 * MAX_PHOTO_BYTES;

pub(super) fn room() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(ROOM))
}

/// A photo in memory.
pub(super) struct Received {
    pub(super) bytes: Vec<u8>,
    /// To be held as long as the bytes.
    pub(super) room: OwnedSemaphorePermit,
}

fn too_large() -> Problem {
    Problem::new(
        StatusCode::PAYLOAD_TOO_LARGE,
        "photo_too_large",
        PHOTO_TOO_LARGE,
    )
}

fn too_slow() -> Problem {
    let detail = "the photo did not arrive in time";
    Problem::new(StatusCode::REQUEST_TIMEOUT, "upload_stalled", detail)
}

pub(super) async fn receive(
    room: &Arc<Semaphore>,
    headers: &HeaderMap,
    mut body: Body,
) -> Result<Received, Problem> {
    let result = timeout(LONGEST, read(room, headers, &mut body)).await;
    let result = result.unwrap_or_else(|_| Err(too_slow()));
    if result.is_err() {
        // The answer goes out now, and whoever listens while sending can stop. The phone does not: it
        // sends everything first. If the connection closed before that, it would never see the
        // answer, and would try again and again.
        tokio::spawn(discard(body));
    }
    result
}

async fn read(
    room: &Arc<Semaphore>,
    headers: &HeaderMap,
    body: &mut Body,
) -> Result<Received, Problem> {
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|length| length.to_str().ok()?.parse::<usize>().ok());
    // Before reading anything. Without a length, it can be as large as is allowed.
    let most = declared.unwrap_or(MAX_PHOTO_BYTES);
    if most > MAX_PHOTO_BYTES {
        return Err(too_large());
    }
    let permits = u32::try_from(most).map_err(|_| too_large())?;
    let room = Arc::clone(room).acquire_many_owned(permits).await;
    let room = room.map_err(|error| Problem::internal(&error))?;
    let mut bytes = Vec::with_capacity(declared.unwrap_or_default());
    let mut is_checked = false;
    loop {
        let frame = timeout(STALLED, body.frame())
            .await
            .map_err(|_| too_slow())?;
        let Some(frame) = frame else { break };
        let frame = frame.map_err(|error| Problem::malformed(error.to_string()))?;
        let Ok(part) = frame.into_data() else { break };
        // The length can be wrong or missing.
        if bytes.len() + part.len() > most {
            return Err(too_large());
        }
        bytes.extend_from_slice(&part);
        if !is_checked && bytes.len() >= HEADER {
            is_checked = true;
            // The rest is still missing, so it always looks damaged if its header is not complete.
            match images::check(&bytes) {
                Err(error @ (ImageError::Unsupported | ImageError::TooLarge)) => {
                    return Err(error.into());
                }
                Ok(()) | Err(ImageError::Damaged(_)) => {}
            }
        }
    }
    Ok(Received { bytes, room })
}

/// Reads the rest without keeping it, but not forever.
async fn discard(mut body: Body) {
    let all = async {
        let mut left = DISCARD;
        while let Ok(Some(Ok(frame))) = timeout(STALLED, body.frame()).await {
            let length = frame.data_ref().map_or(0, |part| part.len());
            match left.checked_sub(length) {
                Some(rest) => left = rest,
                None => break,
            }
        }
    };
    if timeout(LONGEST, all).await.is_err() {
        tracing::debug!("a refused upload took too long");
    }
}
