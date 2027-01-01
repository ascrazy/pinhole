//! Where the mapper is. Android asks them whether this app may know it, and only says it while the page that needs
//! it is open. It stays on this phone.

use pinhole_core::data::Location;

use crate::worker::Tell;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fix {
    At {
        location: Location,
        /// It is somewhere within this distance.
        accuracy_m: f32,
    },
    /// The mapper does not want it.
    Refused,
    /// The phone cannot tell, or not now. It may still do so later.
    Unknown,
}

/// Tells where the mapper is, again and again until [`stop`]. Asks them first if nobody has.
#[cfg(target_os = "android")]
pub fn watch(tell: &Tell) {
    kotlin::want(Some(std::sync::Arc::clone(tell)));
}

#[cfg(target_os = "android")]
pub fn stop() {
    kotlin::want(None);
}

/// A computer does not know it. For trying things out, `PINHOLE_LOCATION=52.5,3.5` says it.
#[cfg(not(target_os = "android"))]
pub fn watch(tell: &Tell) {
    let place = std::env::var("PINHOLE_LOCATION").ok();
    tell(crate::worker::News::Located(
        place
            .and_then(|place| read(&place))
            .map_or(Fix::Refused, |location| Fix::At {
                location,
                accuracy_m: 12.0,
            }),
    ));
}

#[cfg(not(target_os = "android"))]
pub fn stop() {}

#[cfg(not(target_os = "android"))]
fn read(place: &str) -> Option<Location> {
    let (lat, lon) = place.split_once(',')?;
    Some(Location {
        lat: lat.trim().parse().ok()?,
        lon: lon.trim().parse().ok()?,
    })
}

/// `Position.kt` waits here for what the app wants, and says what it knows.
#[cfg(target_os = "android")]
#[allow(unsafe_code)] // The names have to be visible to Android.
mod kotlin {
    use std::{
        ffi::c_void,
        sync::{Condvar, Mutex, MutexGuard, PoisonError},
    };

    use pinhole_core::data::Location;

    use super::Fix;
    use crate::worker::{News, Tell};

    struct Wish {
        /// Who listens, if anybody does.
        tell: Option<Tell>,
        is_new: bool,
    }

    static WISH: Mutex<Wish> = Mutex::new(Wish {
        tell: None,
        is_new: false,
    });
    static CHANGED: Condvar = Condvar::new();

    fn wish() -> MutexGuard<'static, Wish> {
        WISH.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn want(tell: Option<Tell>) {
        *wish() = Wish { tell, is_new: true };
        CHANGED.notify_all();
    }

    fn say(fix: Fix) {
        let tell = wish().tell.clone();
        if let Some(tell) = tell {
            tell(News::Located(fix));
        }
    }

    /// Returns once the app wants something else: to know where the mapper is, or not any more.
    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_Position_waitForWish(
        _env: *mut c_void,
        _this: *mut c_void,
    ) -> u8 {
        let wish = CHANGED.wait_while(wish(), |wish| !wish.is_new);
        let mut wish = wish.unwrap_or_else(PoisonError::into_inner);
        wish.is_new = false;
        u8::from(wish.tell.is_some())
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_Position_found(
        _env: *mut c_void,
        _this: *mut c_void,
        lat: f64,
        lon: f64,
        accuracy_m: f32,
    ) {
        say(Fix::At {
            location: Location { lat, lon },
            accuracy_m,
        });
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_Position_missing(
        _env: *mut c_void,
        _this: *mut c_void,
        is_refused: u8,
    ) {
        say(if is_refused == 0 {
            Fix::Unknown
        } else {
            Fix::Refused
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_for_trying_things_out_is_two_numbers() {
        let here = Location {
            lat: 52.5,
            lon: -3.5,
        };
        assert_eq!(read("52.5, -3.5"), Some(here));
        assert_eq!((read("52.5"), read("here,there")), (None, None));
    }
}
