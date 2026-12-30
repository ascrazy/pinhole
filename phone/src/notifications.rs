//! Whether Android shows the notification about photos on their way, which `Work.kt` makes. The mapper has
//! to allow that, and Android only asks them when the app says so.

/// Whether Android would ask the mapper. Not if they have answered before, in its question or in the
/// settings.
pub fn can_ask() -> bool {
    #[cfg(target_os = "android")]
    {
        // Android knows it at once, so the answer is there before this returns.
        let (tell, answer) = std::sync::mpsc::channel();
        rune_notify::permission(move |permission| {
            #[expect(clippy::let_underscore_must_use, reason = "someone listens below")]
            let _ = tell.send(permission);
        });
        answer.try_recv() == Ok(rune_notify::Permission::NotDetermined)
    }
    #[cfg(not(target_os = "android"))]
    false
}

/// Lets Android ask. `PinholeActivity` hears the answer.
pub fn ask() {
    #[cfg(target_os = "android")]
    rune_notify::request_permission(|_| {});
}
