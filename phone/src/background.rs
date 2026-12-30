//! What Android has to know to let reading go on while another app is on the screen. Without a job that says
//! so, it soon stops an app that nobody sees. `Work.kt` starts and ends that job, and asks here how far the
//! photos are, and whether something has to be sent to OpenStreetMap.

use std::{
    sync::{
        Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// After this long without success, the job ends. Android starts it again later, and the phone can
/// sleep until then.
const PATIENCE: Duration = Duration::from_secs(2 * 60);

/// The work of this app. Android asks from outside, so there is only one.
pub static OURS: LazyLock<Arc<Transfer>> = LazyLock::new(Arc::default);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    /// Photos that are not ready yet, with those that are still being copied.
    pub left: u16,
    /// Photos that are, since there were none left.
    pub done: u16,
    /// Whether nothing has worked for a while.
    pub stuck: bool,
    /// Places that the mapper has published, and that are not on the map yet.
    pub sending: u16,
    /// Whether sending them does not work now.
    pub cannot_send: bool,
}

impl Progress {
    /// As one number, because that is simple to pass to Kotlin. `Work.kt` takes it apart.
    pub fn packed(self) -> i64 {
        i64::from(self.left)
            | i64::from(self.done) << 16
            | i64::from(self.stuck) << 32
            | i64::from(self.sending) << 33
            | i64::from(self.cannot_send) << 49
    }
}

#[derive(Default)]
struct Inner {
    now: Progress,
    /// Photos that were picked, and are not in the outbox yet.
    coming: usize,
    /// Those that have no ticket yet.
    waiting: usize,
    /// Those that are read next, or need their place.
    reading: usize,
    failing: Option<Instant>,
}

impl Inner {
    fn count(&mut self) {
        let left = u16::try_from(self.coming + self.waiting + self.reading).unwrap_or(u16::MAX);
        let arrived = self.now.left.saturating_sub(left);
        self.now.done = match left {
            0 => 0,
            _ => self.now.done.saturating_add(arrived),
        };
        self.now.left = left;
    }
}

#[derive(Default)]
pub struct Transfer {
    inner: Mutex<Inner>,
    /// Whether Android stops this app soon after it leaves the screen, as before version 14.
    only_in_front: AtomicBool,
    changed: Condvar,
    /// Who is told that sending may work again.
    sender: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl Transfer {
    /// `sender` tries to send at once whatever there is.
    pub fn on_send_again(&self, sender: impl Fn() + Send + 'static) {
        let mut known = self.sender.lock().unwrap_or_else(PoisonError::into_inner);
        *known = Some(Box::new(sender));
    }

    pub fn send_again(&self) {
        self.sending_works();
        let sender = self.sender.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(sender) = sender.as_ref() {
            sender();
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut Inner)) {
        let mut inner = self.lock();
        let before = inner.now;
        change(&mut inner);
        if inner.now != before {
            self.changed.notify_all();
        }
    }

    /// The mapper picked photos, and they still have to be copied.
    pub fn picked(&self, photos: usize) {
        self.change(|inner| {
            inner.coming += photos;
            inner.count();
        });
    }

    /// They are copied, and this many photos wait now.
    pub fn copied(&self, photos: usize, waiting: usize) {
        self.change(|inner| {
            inner.coming = inner.coming.saturating_sub(photos);
            inner.waiting = waiting;
            inner.count();
        });
    }

    /// One more photo has a ticket, and this many still need one. Now it has to be read. In between,
    /// there is always something left to do. Otherwise, Android would stop the app.
    pub fn added(&self, waiting: usize) {
        self.change(|inner| {
            inner.waiting = waiting;
            inner.reading += 1;
            inner.count();
        });
    }

    /// How many photos have to be read, or need their place.
    pub fn reads(&self, left: usize) {
        self.change(|inner| {
            inner.reading = left;
            inner.count();
        });
    }

    /// How many photos have no ticket yet.
    pub fn waits(&self, waiting: usize) {
        self.change(|inner| {
            inner.waiting = waiting;
            inner.count();
        });
    }

    pub fn worked(&self) {
        self.change(|inner| {
            inner.failing = None;
            inner.now.stuck = false;
        });
    }

    pub fn failed(&self) {
        self.change(|inner| {
            let since = *inner.failing.get_or_insert_with(Instant::now);
            inner.now.stuck = since.elapsed() >= PATIENCE;
        });
    }

    /// How many places have to be sent, with those that the mapper can still take back.
    pub fn sends(&self, places: usize) {
        self.change(|inner| {
            inner.now.sending = u16::try_from(places).unwrap_or(u16::MAX);
            if places == 0 {
                inner.now.cannot_send = false;
            }
        });
    }

    pub fn sending_works(&self) {
        self.change(|inner| inner.now.cannot_send = false);
    }

    /// It is tried again, but that can take long. The phone need not stay awake for it.
    pub fn sending_fails(&self) {
        self.change(|inner| inner.now.cannot_send = true);
    }

    /// Nobody works any more.
    pub fn end(&self) {
        self.change(|inner| *inner = Inner::default());
    }

    pub fn only_in_front(&self) -> bool {
        self.only_in_front.load(Ordering::Relaxed)
    }

    pub fn now(&self) -> Progress {
        self.lock().now
    }

    /// Waits until the progress is another one than `seen`, as [`Progress::packed`].
    pub fn next(&self, seen: i64) -> i64 {
        let inner = self
            .changed
            .wait_while(self.lock(), |inner| inner.now.packed() == seen)
            .unwrap_or_else(PoisonError::into_inner);
        inner.now.packed()
    }
}

/// What `Work.kt` calls. Only numbers go in and out, so nothing here can go wrong in memory.
#[cfg(target_os = "android")]
#[allow(unsafe_code)] // The names have to be visible to Android.
mod kotlin {
    use std::{ffi::c_void, sync::atomic::Ordering};

    use super::OURS;

    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_Work_next(
        _env: *mut c_void,
        _this: *mut c_void,
        seen: i64,
    ) -> i64 {
        OURS.next(seen)
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_Work_now(
        _env: *mut c_void,
        _this: *mut c_void,
    ) -> i64 {
        OURS.now().packed()
    }

    /// Android has started the job that sends, for example because there is a network again.
    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_Work_sendAgain(
        _env: *mut c_void,
        _this: *mut c_void,
    ) {
        OURS.send_again();
    }

    /// This Android has no such jobs.
    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_Work_onlyInFront(
        _env: *mut c_void,
        _this: *mut c_void,
    ) {
        OURS.only_in_front.store(true, Ordering::Relaxed);
    }

    /// Android has started the job, so there is reason to hope again.
    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_Work_hope(_env: *mut c_void, _this: *mut c_void) {
        OURS.worked();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn now(transfer: &Transfer) -> (u16, u16) {
        let now = transfer.lock().now;
        (now.left, now.done)
    }

    #[test]
    fn counts_from_picking_until_the_last_photo_is_ready() {
        let transfer = Transfer::default();
        transfer.picked(3);
        assert_eq!(now(&transfer), (3, 0));
        // The worker looks after new photos before it has copied them.
        transfer.waits(0);
        assert_eq!(now(&transfer), (3, 0));
        transfer.copied(3, 3);
        transfer.added(2);
        assert_eq!(now(&transfer), (3, 0), "it still has to be read");
        transfer.added(1);
        transfer.reads(1);
        assert_eq!(now(&transfer), (2, 1));
        // More photos join those that are on their way.
        transfer.picked(2);
        transfer.copied(2, 3);
        assert_eq!(now(&transfer), (4, 1));
        for waiting in [2, 1, 0] {
            transfer.added(waiting);
        }
        assert_eq!(now(&transfer), (4, 1));
        transfer.reads(0);
        assert_eq!(transfer.now().packed(), 0);
    }

    #[test]
    fn gives_up_only_after_a_while() {
        let transfer = Transfer::default();
        transfer.waits(1);
        transfer.failed();
        assert!(!transfer.lock().now.stuck);
        transfer.lock().failing = Instant::now().checked_sub(PATIENCE);
        transfer.failed();
        assert!(transfer.lock().now.stuck);
        transfer.worked();
        assert!(!transfer.lock().now.stuck);
        transfer.end();
        assert_eq!(transfer.lock().now.packed(), 0);
    }

    #[test]
    fn what_has_to_be_sent_is_counted_by_itself() {
        let transfer = Transfer::default();
        transfer.sends(2);
        transfer.sending_fails();
        // `Work.kt` takes it apart in the same way.
        let packed = transfer.now().packed();
        assert_eq!((packed & 0xffff, packed >> 33 & 0xffff), (0, 2));
        assert_eq!(packed >> 49 & 1, 1);
        transfer.waits(3);
        assert_eq!(transfer.now().packed() >> 33 & 0xffff, 2);
        transfer.sends(0);
        assert_eq!(transfer.now().packed(), 3);
    }

    #[test]
    fn waits_for_news() {
        let transfer = Arc::new(Transfer::default());
        let other = Arc::clone(&transfer);
        let asks = std::thread::spawn(move || other.next(0));
        transfer.waits(2);
        assert_eq!(asks.join().unwrap(), 2);
    }
}
