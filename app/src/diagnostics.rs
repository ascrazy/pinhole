//! A closed vocabulary for local diagnostics. No free text, identifiers or error payloads.
use crate::{background::OURS, local::now_ms, server::VERSION};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
        mpsc::{self, SyncSender},
    },
    time::Instant,
};

const DAY: i64 = 86_400_000;
const LIMIT: u64 = 250_000;
static WRITER: OnceLock<SyncSender<Request>> = OnceLock::new();
enum Request {
    Record(Event),
    Report {
        clear: bool,
        reply: SyncSender<io::Result<String>>,
    },
}
static SDK: AtomicU32 = AtomicU32::new(0);

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    Read,
    Find,
    PinholeAi,
    ChatGpt,
    Overpass,
    Publish,
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Ok,
    Failed,
    Offline,
    Busy,
    Cancelled,
    NoBudget,
    Waiting,
    Storage,
    Retry,
    Rejected,
    InvalidAnswer,
    Unpaid,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Event {
    Started,
    Visibility {
        visible: bool,
    },
    PreviousExit {
        android_reason: i32,
        at_ms: i64,
    },
    Panic {
        line: u32,
        column: u32,
        site: u64,
    },
    Database {
        damaged: bool,
    },
    DatabaseError,
    Migrated {
        version: u32,
    },
    Import {
        count: usize,
    },
    Imported {
        ok: bool,
    },
    SignInStarted,
    SignInFinished {
        ok: bool,
    },
    Job {
        publishing: bool,
        active: bool,
    },
    Retry {
        busy: bool,
        delay_ms: u64,
    },
    Begin {
        stage: Stage,
        attempt: u32,
    },
    End {
        stage: Stage,
        attempt: u32,
        duration_ms: u64,
        outcome: Outcome,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    at_ms: i64,
    detail: Event,
}

pub(crate) struct Attempt {
    stage: Stage,
    attempt: u32,
    start: Instant,
}
impl Attempt {
    pub(crate) fn begin(stage: Stage) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let attempt = NEXT.fetch_add(1, Ordering::Relaxed);
        record(Event::Begin { stage, attempt });
        Self {
            stage,
            attempt,
            start: Instant::now(),
        }
    }
    pub(crate) fn request<T, E>(stage: Stage, send: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        let attempt = Self::begin(stage);
        let result = send();
        attempt.end(if result.is_ok() {
            Outcome::Ok
        } else {
            Outcome::Failed
        });
        result
    }
    pub(crate) fn end(self, outcome: Outcome) {
        record(Event::End {
            stage: self.stage,
            attempt: self.attempt,
            duration_ms: self.start.elapsed().as_millis() as u64,
            outcome,
        });
    }
}

// One writer at a time, independent of the app database, even during recovery.
struct History {
    dir: PathBuf,
    lock: Mutex<()>,
}
impl History {
    fn new(root: &Path) -> Self {
        Self {
            dir: root.join("diagnostics"),
            lock: Mutex::new(()),
        }
    }

    // Eight segments of at most 250 kB. Retire a segment as soon as its first
    // entry expires. Rotate daily even on quiet phones.
    fn segments(&self, now: i64) -> io::Result<Vec<i64>> {
        fs::create_dir_all(&self.dir)?;
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let Ok(start) = entry.file_name().to_string_lossy().parse::<i64>() else {
                continue;
            };
            if !(now - 7 * DAY..=now).contains(&start) {
                fs::remove_file(entry.path())?;
            } else {
                files.push(start);
            }
        }
        files.sort_unstable();
        Ok(files)
    }
    fn append(&self, now: i64, event: Event) -> io::Result<()> {
        let segments = self.segments(now)?;
        let mut line = serde_json::to_vec(&Entry {
            at_ms: now,
            detail: event,
        })?;
        line.push(b'\n');
        let mut file = self.dir.join(now.to_string());
        if let Some(&last) = segments.last() {
            let current = self.dir.join(last.to_string());
            if now - last < DAY && current.metadata()?.len() + line.len() as u64 <= LIMIT {
                file = current;
            } else {
                if last == now {
                    return Ok(());
                }
                if segments.len() >= 8 {
                    fs::remove_file(self.dir.join(segments[0].to_string()))?;
                }
            }
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(file)?
            .write_all(&line)
    }

    fn events(&self, now: i64) -> io::Result<String> {
        let mut out = String::new();
        for start in self.segments(now)? {
            let bytes = fs::read(self.dir.join(start.to_string()))?;
            for line in bytes.split(|&b| b == b'\n') {
                // A crash can leave a partial line. Only export recognized fields.
                if let Ok(entry) = serde_json::from_slice::<Entry>(line) {
                    out.push_str(&serde_json::to_string(&entry)?);
                    out.push('\n');
                }
            }
        }
        Ok(out)
    }
    fn clear(&self) -> io::Result<()> {
        match fs::remove_dir_all(&self.dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

// The app and Android callbacks never wait for disk I/O. Under load we prefer
// dropping an event to blocking the mapper or growing the queue without limit.
pub(crate) fn record(event: Event) {
    if let Some(writer) = WRITER.get() {
        drop(writer.try_send(Request::Record(event)));
    }
}

pub(crate) fn start(root: &Path) {
    let (writer, requests) = mpsc::sync_channel(256);
    if WRITER.set(writer).is_err() {
        return;
    }
    let history = std::sync::Arc::new(History::new(root));
    let h = history.clone();
    std::thread::spawn(move || {
        for request in requests {
            let Ok(_guard) = h.lock.lock() else {
                break;
            };
            match request {
                Request::Record(event) => drop(h.append(now_ms(), event)),
                Request::Report { clear, reply } => drop(reply.send(snapshot(&h, clear))),
            }
        }
    });
    let h = history;
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(loc) = info.location()
            && let Ok(_guard) = h.lock.try_lock()
        {
            // Fingerprint the source path without including any build-machine paths.
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut hash = DefaultHasher::new();
            loc.file().hash(&mut hash);
            drop(h.append(
                now_ms(),
                Event::Panic {
                    line: loc.line(),
                    column: loc.column(),
                    site: hash.finish(),
                },
            ));
        }
        previous(info);
    }));
    record(Event::Started);
}

pub(crate) fn report(clear: bool) -> io::Result<String> {
    let unavailable = || io::Error::other("diagnostics unavailable");
    let (reply, receiver) = mpsc::sync_channel(1);
    WRITER
        .get()
        .ok_or_else(unavailable)?
        .send(Request::Report { clear, reply })
        .map_err(|_| unavailable())?;
    receiver.recv().map_err(|_| unavailable())?
}

fn snapshot(h: &History, clear: bool) -> io::Result<String> {
    if clear {
        h.clear()?;
    }
    let events = h.events(now_ms())?;
    let progress = OURS.now();
    let version = VERSION.unwrap_or("development");
    let revision = option_env!("PINHOLE_REVISION").unwrap_or("local build");
    let sdk = SDK.load(Ordering::Relaxed);
    let platform = if sdk == 0 {
        "Development host".into()
    } else {
        format!("Android API {sdk}")
    };
    Ok(format!(
        "Pinhole {version} · {platform} · {}\nSource: github.com/ascrazy/pinhole\nRevision: {revision}\nPhotos left: {} · Stalled: {}\nEdits to send: {} · Blocked: {}\n\nEvents, oldest first (JSON Lines)\nTimes are Unix milliseconds. Attempts restart at each launch.\n{events}",
        std::env::consts::ARCH,
        progress.left,
        progress.stuck,
        progress.sending,
        progress.cannot_send
    ))
}

#[cfg(target_os = "android")]
#[allow(unsafe_code)]
mod android {
    use super::*;
    use jni::{
        EnvUnowned,
        objects::{JObject, JString},
    };

    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_PinholeActivity_startDiagnostics<'a>(
        mut env: EnvUnowned<'a>,
        _this: JObject<'a>,
        root: JString<'a>,
        sdk: i32,
    ) {
        env.with_env(|_| -> Result<(), jni::errors::Error> {
            SDK.store(sdk as u32, Ordering::Relaxed);
            start(Path::new(&root.to_string()));
            Ok(())
        })
        .resolve::<jni::errors::LogErrorAndDefault>();
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_PinholeActivity_previousExit(
        _: *mut std::ffi::c_void,
        _: *mut std::ffi::c_void,
        android_reason: i32,
        at_ms: i64,
    ) {
        if at_ms > now_ms() - 7 * DAY {
            record(Event::PreviousExit {
                android_reason,
                at_ms,
            });
        }
    }

    #[unsafe(no_mangle)]
    extern "system" fn Java_me_ascrazy_pinhole_Work_jobState(
        _: *mut std::ffi::c_void,
        _: *mut std::ffi::c_void,
        publishing: u8,
        active: u8,
    ) {
        record(Event::Job {
            publishing: publishing != 0,
            active: active != 0,
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn history_survives_restart_expires_and_can_be_cleared() {
        let root = tempfile::tempdir().unwrap();
        let h = History::new(root.path());
        h.append(DAY, Event::Started).unwrap();
        h.append(3 * DAY, Event::DatabaseError).unwrap();
        let reopened = History::new(root.path());
        let report = reopened.events(8 * DAY + 1).unwrap();
        assert!(!report.contains("started"));
        assert!(report.contains("database_error"));
        assert!(!h.dir.join(DAY.to_string()).exists());
        reopened.clear().unwrap();
        assert!(h.events(9 * DAY).unwrap().is_empty());
        h.append(9 * DAY, Event::Started).unwrap();
        assert_eq!(h.events(9 * DAY).unwrap().lines().count(), 1);
    }

    #[test]
    fn rotation_bounds_storage_and_preserves_the_latest_event() {
        let root = tempfile::tempdir().unwrap();
        let h = History::new(root.path());
        for n in 1..=8 {
            h.append(n, Event::Started).unwrap();
            OpenOptions::new()
                .write(true)
                .open(h.dir.join(n.to_string()))
                .unwrap()
                .set_len(LIMIT)
                .unwrap();
        }
        h.append(9, Event::DatabaseError).unwrap();
        assert_eq!(h.segments(9).unwrap(), (2..=9).collect::<Vec<_>>());
        assert!(h.events(9).unwrap().contains("database_error"));
    }

    #[test]
    fn never_export_unrecognized_data_or_a_partial_line() {
        let root = tempfile::tempdir().unwrap();
        let h = History::new(root.path());
        h.append(1, Event::Started).unwrap();
        let mut file = OpenOptions::new()
            .append(true)
            .open(h.dir.join("1"))
            .unwrap();
        file.write_all(
            br#"{"at_ms":2,"detail":{"event":"visibility","visible":true,"url":"secret"}}
{"at_ms":3,"detail":{"event":"secret"}}
{"at_ms":4"#,
        )
        .unwrap();
        let report = h.events(5).unwrap();
        assert_eq!(report.lines().count(), 1);
        assert!(report.contains("started"));
        assert!(!report.contains("secret"));
    }
}
