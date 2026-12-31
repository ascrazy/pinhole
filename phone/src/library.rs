//! The one place on this phone for all photos and places, whoever is connected to OpenStreetMap. See
//! docs/local-first.md.
//!
//! Older apps had a folder for each mapper, and one for what was added without an account. [`gather`] moves what is
//! in them to the library. Nothing else has these pictures, so an old folder only goes once everything in it is
//! known to be here.

use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use crate::{
    ai::Choice,
    decisions::{Act, Decided, Decisions},
    local::{self, Local, Merged, now_ms},
    outbox::new_id,
    owner::{GUEST, Owner},
    publisher::edits_file,
    session,
};

/// What could not be put next to the rest, such as a damaged list. Something may still be found in it.
const ASIDE: &str = "set-aside";
/// The start of the names of old folders of which everything is here.
const EMPTIED: &str = "emptied-";
/// The same for what is being deleted.
const DELETED: &str = "deleted-";

/// The library, in the app's folder for files or in the one for its cache.
pub fn folder(within: &Path) -> PathBuf {
    within.join("library")
}

/// While this file is there, everything is being deleted.
fn deleting(files: &Path) -> PathBuf {
    files.join("deleting")
}

fn names_file(files: &Path) -> PathBuf {
    folder(files).join("mappers.json")
}

/// The names of those who have been connected to OpenStreetMap here, by their numbers. An edit can still wait for
/// one of them.
pub fn names(files: &Path) -> HashMap<i64, String> {
    let saved = fs::read(names_file(files)).ok();
    let names = saved.and_then(|saved| serde_json::from_slice(&saved).ok());
    names.unwrap_or_default()
}

pub fn remember(files: &Path, owner: &Owner) {
    let mut names = names(files);
    if !owner.is_guest() && names.get(&owner.osm_id) != Some(&owner.name) {
        names.insert(owner.osm_id, owner.name.clone());
        crate::cache::write_json(&names_file(files), &names);
    }
}

/// Before anything here changes on the disk. Tests stop it at each of these points, as when Android ends the app or
/// the phone is full.
fn step() -> io::Result<()> {
    #[cfg(test)]
    tests::step()?;
    Ok(())
}

fn entries(folder: &Path) -> io::Result<Vec<fs::DirEntry>> {
    match fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        entries => entries?.collect(),
    }
}

/// What is saved in a folder is only safe once the folder is, too.
fn sync(folder: &Path) -> io::Result<()> {
    if folder.exists() {
        File::open(folder)?.sync_all()?;
    }
    Ok(())
}

/// Whose old folders there are. The one of `first` comes first, and then what was added without an account.
pub fn old_owners(files: &Path, cache: &Path, first: i64) -> io::Result<Vec<i64>> {
    let mut all = BTreeSet::new();
    for entry in entries(files)?.into_iter().chain(entries(cache)?) {
        let name = entry.file_name();
        let osm_id = name.to_str().and_then(|name| name.strip_prefix("user-"));
        all.extend(osm_id.and_then(|osm_id| osm_id.parse::<i64>().ok()));
    }
    let mut all: Vec<_> = all.into_iter().collect();
    all.sort_by_key(|osm_id| (*osm_id != first, *osm_id != GUEST, *osm_id));
    Ok(all)
}

/// Whether both files have the same contents.
fn is_same(a: &Path, b: &Path) -> io::Result<bool> {
    Ok(fs::metadata(a)?.len() == fs::metadata(b)?.len() && fs::read(a)? == fs::read(b)?)
}

/// Puts a file next to the others in `to`. If there is another one with this name, it goes to `aside`.
fn move_file(from: &Path, to: &Path, aside: &Path) -> io::Result<()> {
    step()?;
    let name = from.file_name().unwrap_or_default();
    let target = to.join(name);
    let is_there = fs::metadata(&target).is_ok_and(|file| file.len() > 0);
    if !is_there {
        fs::create_dir_all(to)?;
        return fs::rename(from, target);
    }
    // Copies of the same photo are equally good, even if another version of the app has made them.
    let is_copy = name.to_string_lossy().ends_with(".jpg");
    if is_copy || is_same(from, &target)? {
        return fs::remove_file(from);
    }
    fs::create_dir_all(aside)?;
    let mut other = aside.join(name);
    if other.exists() {
        other = aside.join(format!("{}-{}", new_id(), name.to_string_lossy()));
    }
    fs::rename(from, other)
}

/// Moves all files of a folder, and those of the folders in it.
fn move_all(from: &Path, to: &Path, aside: &Path) -> io::Result<()> {
    for entry in entries(from)? {
        let name = entry.file_name();
        if entry.file_type()?.is_dir() {
            move_all(&entry.path(), &to.join(&name), &aside.join(&name))?;
        } else {
            move_file(&entry.path(), to, aside)?;
        }
    }
    sync(to)?;
    sync(aside)
}

/// Moves what the mapper has decided and is not carried out yet. "Publish" needs to know who that was, which very
/// old files only say by their folder.
fn move_decisions(from: &Path, to: &Path, aside: &Path, osm_id: i64) -> io::Result<()> {
    let old = from.join("decisions");
    for entry in entries(&old)? {
        let decided = fs::read(entry.path())?;
        let decided = serde_json::from_slice::<Decided>(&decided).ok();
        if let Some(decided) = decided.filter(|it| it.act == Act::Done && it.osm_id == GUEST)
            && osm_id != GUEST
        {
            step()?;
            Decisions::within(to).save(&Decided { osm_id, ..decided })?;
            step()?;
            fs::remove_file(entry.path())?;
        }
    }
    move_all(&old, &to.join("decisions"), &aside.join("decisions"))
}

/// Moves everything of all mappers to the library. `last` is who was signed in last. It can be stopped at any
/// moment, and does the rest the next time. Returns whether a damaged list was set aside.
///
/// Nobody else may have a file open there.
pub fn gather(files: &Path, cache: &Path, last: i64) -> local::Result<bool> {
    sweep(files, cache);
    let owners = old_owners(files, cache, last)?;
    if owners.is_empty() {
        return Ok(false);
    }
    let library = folder(files);
    // A newer app may have used one of them. Then only that one knows what to do.
    for osm_id in &owners {
        let old = files.join(session::folder(*osm_id));
        if old.exists() {
            drop(Local::open(&old)?);
        }
    }
    drop(Local::open(&library)?);
    choose(files, &library, &owners, last)?;
    let mut was_damaged = false;
    for osm_id in owners {
        was_damaged |= move_in(files, cache, osm_id)?;
    }
    sweep(files, cache);
    Ok(was_damaged)
}

/// The AI that whoever was signed in last has put first stays that. Without an account, somebody may have chosen as
/// well.
fn choose(files: &Path, library: &Path, owners: &[i64], last: i64) -> io::Result<()> {
    let target = Choice::file(library);
    if target.exists() {
        return Ok(());
    }
    let chosen = |osm_id: &i64| Choice::file(&files.join(session::folder(*osm_id)));
    let own = chosen(&last);
    let mut others = owners.iter().map(chosen);
    let found = if last != GUEST {
        own.exists().then_some(own)
    } else {
        others.find(|file| file.exists())
    };
    step()?;
    match found {
        // Complete or not at all.
        Some(found) => {
            let partial = target.with_extension("partial");
            fs::copy(found, &partial)?;
            fs::rename(partial, target)
        }
        // Otherwise, the next start could take another one, once the folder of the last one is gone.
        None => {
            Choice::default().save(files);
            Ok(())
        }
    }
}

fn move_in(files: &Path, cache: &Path, osm_id: i64) -> local::Result<bool> {
    let name = session::folder(osm_id);
    let (old, library) = (files.join(&name), folder(files));
    let aside = library.join(ASIDE).join(&name);
    let mut was_damaged = false;
    // Android can empty the cache, but until it does, it may have the only copy of a photo.
    let old_cache = cache.join(&name);
    if old_cache.exists() {
        let edits = old_cache.join("edits.json");
        if edits.exists() {
            fs::create_dir_all(folder(cache))?;
            step()?;
            fs::rename(edits, edits_file(cache, osm_id))?;
        }
        move_all(&old_cache, &folder(cache), &aside.join("cache"))?;
        step()?;
        fs::rename(&old_cache, cache.join(format!("{EMPTIED}{}", new_id())))?;
    }
    if !old.exists() {
        return Ok(false);
    }
    for part in ["photos", "answers", "outbox"] {
        move_all(&old.join(part), &library.join(part), &aside.join(part))?;
    }
    move_decisions(&old, &library, &aside, osm_id)?;
    step()?;
    {
        let from = Local::open(&old)?;
        was_damaged |= from.was_damaged;
        let decided = Decisions::within(&library).tickets()?;
        let to = Local::open(&library)?;
        to.merge(Merged {
            from: &from,
            osm_id,
            decided,
        })?;
        drop(to);
        step()?;
        // As it is on the disk now, and not as this knows it.
        if !Local::open(&library)?.has_all_of(&from)? {
            return Err(io::Error::other("not everything has arrived").into());
        }
    }
    // Whatever else is there: damaged lists, and what nobody knows any more.
    let is_known = |name: &str| name.starts_with("pinhole.db") || name.starts_with("ai.");
    for entry in entries(&old)? {
        let name = entry.file_name();
        let is_folder = entry.file_type()?.is_dir();
        if is_folder {
            move_all(&entry.path(), &aside.join(&name), &aside.join("others"))?;
        } else if !is_known(&name.to_string_lossy()) {
            was_damaged |= name.to_string_lossy().starts_with("damaged-");
            move_file(&entry.path(), &aside, &aside.join("others"))?;
        }
    }
    sync(&aside)?;
    sync(&library)?;
    step()?;
    // At once, so that half a folder is never taken for a whole one.
    fs::rename(&old, files.join(format!("{EMPTIED}{}", new_id())))?;
    sync(files)?;
    Ok(was_damaged)
}

/// Removes the folders of which nothing is needed any more.
fn sweep(files: &Path, cache: &Path) {
    let all = [files, cache].map(|within| entries(within).unwrap_or_default());
    for entry in all.into_iter().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(EMPTIED) || name.starts_with(DELETED) {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "it is tried again at the next start"
            )]
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Deletes all photos, and everything that is known and decided about them. From here on, nothing brings it back:
/// if it is stopped, [`finish_deleting`] does the rest at the next start. `accounts` are those of which our server
/// may still have something.
///
/// Nobody else may have a file open there.
pub fn delete(files: &Path, cache: &Path, accounts: &[i64]) -> local::Result<()> {
    let accounts = serde_json::to_vec(accounts)?;
    let mark = deleting(files);
    let partial = mark.with_extension("partial");
    fs::write(&partial, accounts)?;
    File::open(&partial)?.sync_all()?;
    fs::rename(partial, mark)?;
    sync(files)?;
    finish_deleting(files, cache)
}

/// It did not work, and the app goes on. What is added from now on must not be deleted at the next start.
pub fn give_up_deleting(files: &Path) {
    #[expect(clippy::let_underscore_must_use, reason = "there may be none")]
    let _ = fs::remove_file(deleting(files));
}

pub fn finish_deleting(files: &Path, cache: &Path) -> local::Result<()> {
    let mark = deleting(files);
    let accounts = match fs::read(&mark) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        accounts => serde_json::from_slice::<Vec<i64>>(&accounts?).unwrap_or_default(),
    };
    // Something may still be in the old folders, if there was a problem with them.
    let old = old_owners(files, cache, GUEST)?;
    let accounts: Vec<_> = accounts.into_iter().chain(old.iter().copied()).collect();
    let library = folder(files);
    step()?;
    Local::open(&library)?.clear(&accounts)?;
    let put_away = |path: PathBuf, within: &Path| {
        step()?;
        fs::rename(
            path,
            within.join(format!("{DELETED}{}-{}", now_ms(), new_id())),
        )
    };
    for entry in entries(&library)? {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // The rest is about the phone and not about photos.
        let stays = ["pinhole.db", "ai.json", "mappers.json"];
        if !stays.iter().any(|known| name.starts_with(known)) {
            put_away(entry.path(), files)?;
        }
    }
    for within in [files, cache] {
        for osm_id in &old {
            let folder = within.join(session::folder(*osm_id));
            if folder.exists() {
                put_away(folder, within)?;
            }
        }
    }
    if folder(cache).exists() {
        put_away(folder(cache), cache)?;
    }
    sync(&library)?;
    sync(files)?;
    step()?;
    fs::remove_file(mark)?;
    sync(files)?;
    sweep(files, cache);
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::{cell::Cell, collections::BTreeMap};

    use pinhole_api::TicketState;

    use super::*;
    use crate::ai::Ai;

    thread_local! {
        /// How many steps there are before it is stopped.
        static LEFT: Cell<Option<usize>> = const { Cell::new(None) };
    }

    pub(super) fn step() -> io::Result<()> {
        LEFT.with(|left| match left.get() {
            Some(0) => Err(io::Error::other("stopped")),
            some => {
                left.set(some.map(|some| some - 1));
                Ok(())
            }
        })
    }

    /// Does something that is stopped after so many steps. False if it had fewer.
    fn stopped_after<T>(steps: usize, work: impl FnOnce() -> local::Result<T>) -> bool {
        LEFT.set(Some(steps));
        let done = work();
        LEFT.set(None);
        done.is_err()
    }

    struct Phone {
        _folder: tempfile::TempDir,
        files: PathBuf,
        cache: PathBuf,
    }

    fn copy(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in entries(from).unwrap() {
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy(&entry.path(), &target);
            } else {
                fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    /// What the app before this one left on a phone, see tests/data/phones/README.md.
    fn phone(state: &str) -> Phone {
        let folder = tempfile::tempdir().unwrap();
        copy(&Path::new("tests/data/phones").join(state), folder.path());
        let (files, cache) = (folder.path().join("files"), folder.path().join("cache"));
        fs::create_dir_all(&cache).unwrap();
        Phone {
            _folder: folder,
            files,
            cache,
        }
    }

    /// All files in a folder and in those in it, with their contents.
    fn contents(folder: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut all = BTreeMap::new();
        for entry in entries(folder).unwrap() {
            let name = entry.file_name().into_string().unwrap();
            if entry.file_type().unwrap().is_dir() {
                let inner = contents(&entry.path()).into_iter();
                all.extend(inner.map(|(inner, bytes)| (format!("{name}/{inner}"), bytes)));
            } else {
                all.insert(name, fs::read(entry.path()).unwrap());
            }
        }
        all
    }

    impl Phone {
        fn gather(&self) -> local::Result<bool> {
            let last = Owner::load(&self.files).osm_id;
            gather(&self.files, &self.cache, last)
        }

        fn local(&self) -> Local {
            Local::open(&folder(&self.files)).unwrap()
        }

        /// Everything in the library: its files, and what is known about each photo.
        fn library(&self) -> (BTreeMap<String, Vec<u8>>, Vec<String>) {
            let local = self.local();
            let mut known: Vec<_> = local
                .records()
                .iter()
                .map(|record| serde_json::to_string(record).unwrap())
                .collect();
            known.sort();
            known.extend(local.walks().iter().map(|walk| format!("{walk:?}")));
            known.push(format!("{:?}", local.may_miss_any().unwrap()));
            drop(local);
            let mut files = contents(&folder(&self.files));
            files.retain(|name, _| !name.starts_with("pinhole.db"));
            (files, known)
        }

        fn put(&self, name: &str, bytes: &[u8]) {
            let path = self.files.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }

        /// Whether none of the old folders is left.
        fn is_tidy(&self) -> bool {
            let names = |folder| entries(folder).unwrap().into_iter();
            let mut names = names(&self.files)
                .chain(names(&self.cache))
                .map(|entry| entry.file_name().into_string().unwrap());
            !names.any(|name| name.contains("user-") || name.starts_with(EMPTIED))
        }
    }

    /// By the photo: how far it is, and who has published it into which changeset.
    fn edits(phone: &Phone) -> BTreeMap<String, (TicketState, Option<i64>, Option<i64>)> {
        let records = phone.local().records().into_iter();
        let edit = |record: pinhole_core::record::Record| {
            let sending = record.sending.as_ref();
            let edit = (
                record.state,
                sending.and_then(|sending| sending.author),
                sending.and_then(|sending| sending.changeset),
            );
            (record.photos[0].sha256.clone(), edit)
        };
        records.map(edit).collect()
    }

    fn count(phone: &Phone, state: TicketState) -> usize {
        edits(phone).values().filter(|edit| edit.0 == state).count()
    }

    const STATES: [&str; 4] = ["guest", "mapper", "two-mappers", "signed-out"];

    #[test]
    fn every_phone_from_before_has_everything_afterwards() {
        for state in STATES {
            let phone = phone(state);
            let mut pictures = BTreeMap::new();
            for (name, bytes) in contents(&phone.files) {
                if let Some((_, name)) = name.split_once("/photos/") {
                    pictures.insert(format!("photos/{name}"), bytes);
                }
            }
            assert!(!phone.gather().unwrap());
            assert!(phone.is_tidy(), "{state}");
            let (files, _) = phone.library();
            for (name, bytes) in &pictures {
                let now = &files[name];
                assert!(now == bytes || name.ends_with(".jpg"), "{state}: {name}");
            }
            assert_eq!(files.keys().filter(|name| name.contains(ASIDE)).count(), 0);
            // Every photo has a ticket, and every ticket its picture.
            for photo in edits(&phone).keys() {
                let is_it = |name: &&String| name.contains(photo);
                assert!(files.keys().any(|name| is_it(&name)), "{state}: {photo}");
            }
            // The next start has nothing to do.
            let before = phone.library();
            assert!(!phone.gather().unwrap());
            assert_eq!(phone.library(), before);
        }
    }

    #[test]
    fn each_edit_keeps_its_author_and_its_changeset() {
        let phone = phone("signed-out");
        phone.gather().unwrap();
        // Five of Anna's, three of the developer's and two without an account. Two photos were there twice.
        let edits = edits(&phone);
        assert_eq!(edits.len(), 8);
        let ready: Vec<_> = edits
            .values()
            .filter(|edit| edit.0 == TicketState::Ready)
            .map(|edit| (edit.1, edit.2))
            .collect();
        let count = |edit| ready.iter().filter(|known| **known == edit).count();
        assert_eq!(
            count((Some(42), Some(5002))),
            1,
            "nobody knows how it ended"
        );
        assert_eq!(count((Some(42), None)), 1);
        assert_eq!(count((Some(1), None)), 2);
        let local = phone.local();
        let sent = local.of_changeset(5001).unwrap().unwrap();
        assert_eq!(local.record(&sent).unwrap().state, TicketState::Sent);
        assert!(local.of_changeset(5002).unwrap().is_some());
        // All of them came after phones kept everything, so our server has nothing of theirs.
        assert!(!local.may_miss_any().unwrap());
        // Anna had chosen. Nobody was signed in, so it is not certain that it was her phone.
        assert_eq!(Choice::load(&phone.files).first, Ai::ChatGpt);
    }

    #[test]
    fn a_publish_that_waited_for_its_time_still_counts_for_whoever_tapped_it() {
        let phone = phone("two-mappers");
        phone.gather().unwrap();
        let (waiting, lost) = Decisions::new(&phone.files).waiting().unwrap();
        assert_eq!((waiting.len(), lost), (1, 0));
        assert_eq!((&waiting[0].act, waiting[0].osm_id), (&Act::Done, 1));
        assert!(phone.local().record(&waiting[0].ticket_id).is_some());
        // She was signed in last, and had not chosen an AI.
        assert_eq!(Choice::load(&phone.files), Choice::default());
    }

    #[test]
    fn it_can_be_stopped_at_any_step() {
        for state in STATES {
            let whole = phone(state);
            whole.gather().unwrap();
            let expected = whole.library();
            let mut steps = 0;
            loop {
                let phone = phone(state);
                if !stopped_after(steps, || phone.gather()) {
                    break;
                }
                // Nobody looks at the next start either before it is stopped again.
                stopped_after(steps / 2, || phone.gather());
                phone.gather().unwrap();
                assert_eq!(phone.library(), expected, "{state}, {steps}");
                assert!(phone.is_tidy());
                steps += 1;
            }
            assert!(steps > 8, "{state}: {steps}");
        }
    }

    #[test]
    fn what_was_added_in_between_stays() {
        // The phone was full, so the app went on without the rest.
        let phone = phone("signed-out");
        assert!(stopped_after(12, || phone.gather()));
        phone.put("library/photos/original-new", b"new");
        phone.put("library/outbox/w/2026_x.photo", b"x");
        phone.gather().unwrap();
        let (files, known) = phone.library();
        assert_eq!(files["photos/original-new"], b"new");
        assert_eq!(files["outbox/w/2026_x.photo"], b"x");
        assert!(known.len() > 8);
    }

    #[test]
    fn nothing_is_lost_that_does_not_fit() {
        let phone = phone("mapper");
        phone.put("user-42/photos/original-a", b"one");
        phone.put("user-7/photos/original-a", b"another");
        phone.put("user-7/outbox/w/none_b.photo", b"waits");
        phone.put("user-7/pinhole.db", &[7; 5000]);
        phone.put("user-7/pinhole.db-wal", b"");
        phone.put("user-7/what-is-this", b"?");
        // From before phones kept their photos themselves.
        fs::create_dir_all(phone.cache.join("user-7")).unwrap();
        fs::write(phone.cache.join("user-7/unread-c.photo"), b"only copy").unwrap();
        fs::write(phone.cache.join("user-7/edits.json"), b"{}").unwrap();
        assert!(phone.gather().unwrap(), "it says that a list was damaged");
        let (files, _) = phone.library();
        assert_eq!(files["photos/original-a"], b"one");
        assert_eq!(files["set-aside/user-7/photos/original-a"], b"another");
        assert_eq!(files["outbox/w/none_b.photo"], b"waits");
        assert_eq!(files["set-aside/user-7/what-is-this"], b"?");
        let is_damaged = |name: &&String| name.starts_with("set-aside/user-7/damaged-");
        let damaged = files.keys().find(is_damaged).unwrap();
        assert_eq!(files[damaged], [7; 5000]);
        let cached = fs::read(folder(&phone.cache).join("unread-c.photo")).unwrap();
        assert_eq!(cached, b"only copy");
        assert!(edits_file(&phone.cache, 7).exists() && phone.is_tidy());
        // Without the list, only our server knows what there was.
        assert!(phone.local().may_miss_some(7).unwrap());
        assert!(!phone.local().may_miss_some(42).unwrap());
        assert_eq!(count(&phone, TicketState::Sent), 1);
    }

    #[test]
    fn a_folder_of_a_newer_app_is_left_alone() {
        let phone = phone("signed-out");
        let db = rusqlite::Connection::open(phone.files.join("user-1/pinhole.db")).unwrap();
        db.pragma_update(None, "user_version", 99).unwrap();
        drop(db);
        let before = contents(&phone.files.join("user-42/photos"));
        assert!(matches!(phone.gather(), Err(local::Error::TooNew)));
        assert_eq!(contents(&phone.files.join("user-42/photos")), before);
    }

    #[test]
    fn deleting_everything_can_be_stopped_too() {
        let mut steps = 0;
        loop {
            let phone = phone("signed-out");
            phone.gather().unwrap();
            phone.put("library/set-aside/user-7/original-a", b"another");
            fs::create_dir_all(folder(&phone.cache)).unwrap();
            fs::write(folder(&phone.cache).join("large-a.jpg"), b"a").unwrap();
            let delete = || delete(&phone.files, &phone.cache, &[42]);
            let is_stopped = stopped_after(steps, delete);
            finish_deleting(&phone.files, &phone.cache).unwrap();
            let left: Vec<_> = contents(&phone.files).into_keys().collect();
            let stays = |name: &String| {
                ["owner.json", "servers.json", "library/ai.json"].contains(&name.as_str())
                    || name.starts_with("library/pinhole.db")
            };
            assert!(left.iter().all(stays), "{steps}: {left:?}");
            assert!(contents(&phone.cache).is_empty());
            let local = phone.local();
            assert!(local.records().is_empty() && local.is_imported(42).unwrap());
            assert_eq!(Choice::load(&phone.files).first, Ai::ChatGpt);
            // What is added from now on stays at the next start.
            phone.put("library/photos/original-new", b"new");
            finish_deleting(&phone.files, &phone.cache).unwrap();
            assert_eq!(contents(&phone.files.join("library/photos")).len(), 1);
            if !is_stopped {
                break;
            }
            steps += 1;
        }
        assert!(steps > 3);
    }

    #[test]
    fn a_deletion_that_failed_does_not_touch_what_comes_later() {
        let phone = phone("mapper");
        phone.gather().unwrap();
        assert!(stopped_after(0, || delete(&phone.files, &phone.cache, &[])));
        give_up_deleting(&phone.files);
        let before = phone.library();
        finish_deleting(&phone.files, &phone.cache).unwrap();
        assert_eq!(phone.library(), before);
    }

    #[test]
    fn names_are_kept_for_what_still_waits() {
        let folder = tempfile::tempdir().unwrap();
        remember(folder.path(), &Owner::default());
        assert!(names(folder.path()).is_empty());
        for (osm_id, name) in [(7, "Anna"), (8, "Tom"), (7, "Anna B")] {
            let name = name.into();
            remember(folder.path(), &Owner { osm_id, name });
        }
        let names = names(folder.path());
        assert_eq!((names[&7].as_str(), names[&8].as_str()), ("Anna B", "Tom"));
    }
}
