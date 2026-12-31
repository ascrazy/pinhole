//! The landing page, for people who open the service's address in a browser.

use axum::{
    Router,
    http::header::{CACHE_CONTROL, CONTENT_TYPE},
    response::Html,
    routing::get,
};

use super::Shared;

const PAGE: &str = include_str!("../../../site/index.html");

/// What the page loads, with its type.
const FILES: [(&str, &str, &[u8]); 5] = [
    (
        "/site/inbox.webp",
        "image/webp",
        include_bytes!("../../../site/inbox.webp"),
    ),
    (
        "/site/review.webp",
        "image/webp",
        include_bytes!("../../../site/review.webp"),
    ),
    (
        "/site/edit.webp",
        "image/webp",
        include_bytes!("../../../site/edit.webp"),
    ),
    (
        "/site/bricolage.woff2",
        "font/woff2",
        include_bytes!("../../../site/bricolage.woff2"),
    ),
    (
        "/site/inter.woff2",
        "font/woff2",
        include_bytes!("../../../site/inter.woff2"),
    ),
];

pub(crate) fn routes() -> Router<Shared> {
    let page = Router::new().route("/", get(|| async { Html(PAGE) }));
    FILES.into_iter().fold(page, |router, (path, kind, file)| {
        // Their names stay the same when they change, so browsers must ask again some day.
        let headers = [
            (CONTENT_TYPE, kind),
            (CACHE_CONTROL, "public, max-age=86400"),
        ];
        router.route(path, get(move || async move { (headers, file) }))
    })
}
