# Local diagnostics

Open **Settings → This phone → Diagnostics** after a problem. The preview
shows everything that **Export report** will save, including all pages.
Choose a local folder to keep the copy on the phone. A cloud folder or an
agent you send it to may keep its own copy. **Clear history** removes the
private log. It leaves exported copies alone and new events start accumulating
again immediately.

The report can reveal when you used Pinhole, how many photos or edits were
waiting, which services you used and whether they worked. Check it before
sharing. Pinhole never uploads diagnostics. There is no device or account
identifier in the report.

## Reading a report

The header identifies the build, platform and processing queues at preview
time. Release builds include the Git revision. The remaining lines starting
with `{` are JSON, oldest first. Each has a Unix timestamp in milliseconds
(`at_ms`) and a `detail` object. See [the event definitions](../app/src/diagnostics.rs).

* Within a launch, pair `begin` and `end` by `attempt`. A read or place
  search can include several AI requests, map lookups or retries. Durations
  use a monotonic clock. A missing end can also mean work was still running,
  the process stopped or an event was dropped.
* `previous_exit` comes from Android 11 or later. Its nested time belongs to
  the previous process. Interpret `android_reason` using
  [ApplicationExitInfo](https://developer.android.com/reference/android/app/ApplicationExitInfo).
* A Rust panic records the source line, column and a fingerprint of the
  source path. It omits the message and stack. Native crashes may only have
  an Android exit reason.

## Storage and privacy

Android keeps the files under `noBackupFilesDir/diagnostics`. On each write
or preview Pinhole removes segments older than seven days. It rotates at
250,000 bytes or one day and keeps at most eight segments. The bounded writer
queue can drop events under load. A sudden exit can lose pending writes.
Panic logging tries the file lock directly without waiting.

Add only explicit event variants with closed categories, counts, flags and
timings. Never pass through messages, URLs, credentials, coordinates, photo
data, filenames, user content or persistent identifiers. The exporter
decodes and re-encodes known entries and skips incomplete or unknown records.
