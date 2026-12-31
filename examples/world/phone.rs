//! Puts the example photos where the app keeps those that were just picked, so that it adds them when it starts.
//! See phone/src/outbox.rs.

use std::{fs, path::Path};

use pinhole_ai::photo::hash;
use pinhole_core::data::{Clock, Taken};

pub(crate) fn fill(outbox: &Path) {
    for file in fs::read_dir(format!("{}/photos", super::FOLDER)).unwrap() {
        let file = file.unwrap();
        let bytes = fs::read(file.path()).unwrap();
        // One of them has none, to try that in the app.
        if Taken::of_photo(&bytes).location().is_none() {
            continue;
        }
        let name = file.file_name().into_string().unwrap();
        let walk = outbox.join(format!("00000000-0000-7000-8000-00000000000{}", &name[..1]));
        fs::create_dir_all(&walk).unwrap();
        let time = Clock::of_photo(&bytes).local.unwrap();
        fs::write(walk.join(format!("{time}_{}.photo", hash(&bytes))), bytes).unwrap();
    }
}
