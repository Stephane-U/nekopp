// Neko++ -- a GPU-rendered text editor.
// Copyright (C) 2026 Stéphane Urdy
//
// This program is free software: you can redistribute it and/or modify it
// under the terms of the GNU General Public License as published by the Free
// Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful, but WITHOUT
// ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
// FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License for
// more details.
//
// You should have received a copy of the GNU General Public License along with
// this program. If not, see <https://www.gnu.org/licenses/>.

//! Updating the program from its own release page.
//!
//! An AppImage is one file, which is the whole reason this is possible: the
//! release page publishes `npp-x86_64.AppImage` under the same name every time,
//! so a newer build is the same file with other bytes, and installing it is
//! writing those bytes over it. No package manager, no root, no path to
//! discover.
//!
//! Three questions, kept apart because each one can be answered by a test
//! without a network:
//!
//! * *Is there a newer one?* [`Release::parse`] reads the feed's JSON,
//!   [`verdict`] compares it with the running version.
//! * *Is the download the file the release published?* [`verify`] checks the
//!   SHA-256 the feed carries for the asset against what arrived. A download
//!   that fails it is deleted rather than installed: a truncated AppImage
//!   would replace a working editor with a file that does not start.
//! * *Where does it go?* [`install`] writes the bytes beside the image and
//!   renames them over it. `rename` is atomic within a directory, so the file
//!   is either the old build or the new one, never half of each -- and on Linux
//!   it is allowed while that file is the running program, because the running
//!   program is an inode the name no longer has to point at.
//!
//! The transport is `curl`, or `wget` when curl is not installed. A TLS stack
//! is a dependency the size of this editor, and the alternative -- trusting the
//! bytes because they arrived over a connection we opened -- is the one thing a
//! self-updater must not do. So the connection is somebody else's, and the file
//! is checked here: the digest is the security boundary, not the transport.
//!
//! Nothing here is offered when the program is not an AppImage. A copy that a
//! package manager installed belongs to that package manager, and a copy built
//! from source belongs to whoever built it; [`Target`] is the answer to "which
//! kind am I", and only one of the three answers updates itself.

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

/// The release feed: GitHub's "latest release" for this project.
///
/// `latest` rather than a version in the address: the feed resolves to whatever
/// the newest published release is, so the program never has to know a version
/// number to ask about one.
pub const FEED: &str =
    "https://api.github.com/repos/Stephane-U/nekopp/releases/latest";

/// The asset an AppImage updates itself from.
///
/// The name has no version in it, and that is a requirement rather than a
/// convenience: the update replaces the file it is running from, so the file has
/// to be the one the next release will publish under the same name.
pub const ASSET: &str = "npp-x86_64.AppImage";

/// The page a person is sent to when the program cannot update itself.
pub const PAGE: &str = "https://github.com/Stephane-U/nekopp/releases/latest";

/// How long between two automatic checks.
///
/// A day is the interval every program of this shape has settled on: long
/// enough that a user who opens the editor twice an hour is not asking GitHub
/// twice an hour, short enough that a release reaches someone the day after it
/// is published.
pub const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// The version this binary was built as.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// [`CURRENT`] as a [`Version`].
///
/// The crate's own number always parses -- `cargo` refuses a package whose
/// version is not three numbers -- so the fallback is there to keep this total,
/// not because it is reachable.
pub fn current_version() -> Version {
    Version::parse(CURRENT).unwrap_or(Version {
        major: 0,
        minor: 0,
        patch: 0,
    })
}

/// A version, as three numbers.
///
/// Only the three are kept. A tag may carry a `v` in front and a pre-release
/// suffix behind, and neither changes which build is newer for a program that
/// publishes releases and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    /// Reads `v0.7.3`, `0.7.3`, `0.7.3-rc1` or `0.7`.
    ///
    /// A missing field counts as zero, so `0.7` is `0.7.0`; anything that does
    /// not start with three-or-fewer numbers is not a version at all.
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.trim();
        let text = text
            .strip_prefix('v')
            .or_else(|| text.strip_prefix('V'))
            .unwrap_or(text);
        let numbers = text.split(['-', '+']).next().unwrap_or_default();
        let parts: Vec<&str> = numbers.split('.').collect();
        // Four fields is an address; an empty field is a dot with nothing on one
        // side of it. Neither is a version, and accepting one would make the
        // comparison below a guess.
        if parts.is_empty() || parts.len() > 3 {
            return None;
        }
        if parts
            .iter()
            .any(|part| part.is_empty() || !part.chars().all(|ch| ch.is_ascii_digit()))
        {
            return None;
        }
        let field = |at: usize| -> u32 {
            parts
                .get(at)
                .and_then(|part| part.parse().ok())
                .unwrap_or(0)
        };
        Some(Version {
            major: field(0),
            minor: field(1),
            patch: field(2),
        })
    }

    /// The three numbers as the About box and the release page write them.
    pub fn text(&self) -> String {
        format!("{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text())
    }
}

/// One file on the release page.
///
/// `sha256` is the digest GitHub computes and publishes per asset, lower case
/// and without the `sha256:` prefix the API puts in front of it. It is the only
/// thing in this struct that is trusted after the download: the size and the
/// name are conveniences, the digest is the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

impl Asset {
    /// The size as a sentence says it: `9.8 MB`, or `912 KB` for something
    /// small enough that megabytes would round it to one decimal of nothing.
    pub fn size_text(&self) -> String {
        megabytes(self.size)
    }
}

/// A published release: its tag, its version and everything it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    pub assets: Vec<Asset>,
}

impl Release {
    /// Reads the feed's JSON.
    ///
    /// Only four fields are read, and the shape is GitHub's, so a missing one is
    /// reported by name rather than as "unexpected end of input": the answer
    /// ends up in a dialog a user reads, and "no tag_name in the release feed"
    /// says what to do about it -- try again later -- where a parser's message
    /// does not.
    pub fn parse(json: &str) -> Result<Release, String> {
        let root: Value =
            serde_json::from_str(json).map_err(|err| format!("the feed did not answer with JSON: {err}"))?;
        // An API error -- a rate limit, a deleted release -- is an object with a
        // `message` and no tag, and its message is the useful part.
        if let Some(message) = root.get("message").and_then(Value::as_str) {
            let message = message.trim();
            if !message.is_empty() {
                return Err(format!("GitHub says: {message}"));
            }
        }
        let tag = root
            .get("tag_name")
            .and_then(Value::as_str)
            .ok_or_else(|| "the release feed carries no tag".to_string())?
            .to_string();
        let version = Version::parse(&tag)
            .ok_or_else(|| format!("`{tag}` is not a version"))?;
        let mut assets = Vec::new();
        for asset in root
            .get("assets")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let Some(name) = asset.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(url) = asset.get("browser_download_url").and_then(Value::as_str)
            else {
                continue;
            };
            assets.push(Asset {
                name: name.to_string(),
                url: url.to_string(),
                size: asset.get("size").and_then(Value::as_u64).unwrap_or(0),
                sha256: digest_of(asset).unwrap_or_default(),
            });
        }
        Ok(Release {
            tag,
            version,
            assets,
        })
    }

    /// The asset published under `name`.
    pub fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|asset| asset.name == name)
    }
}

/// The digest GitHub publishes for an asset, as bare lower-case hex.
///
/// The field is `sha256:<hex>` today and was absent before GitHub added it, so
/// an asset without one comes back empty and [`verify`] refuses the download:
/// no digest is not the same answer as any digest.
fn digest_of(asset: &Value) -> Option<String> {
    let digest = asset.get("digest").and_then(Value::as_str)?;
    let hex = digest
        .strip_prefix("sha256:")
        .or_else(|| digest.strip_prefix("SHA256:"))
        .unwrap_or(digest)
        .trim();
    if hex.len() != 64 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    Some(hex.to_ascii_lowercase())
}

/// Which kind of copy is running, which decides whether it may update itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// An AppImage, at the path it was started from.
    AppImage(PathBuf),
    /// Installed by a package manager, under the system prefix.
    Package,
    /// Built and run from a target directory.
    Build,
}

impl Target {
    /// Classifies a copy from the two facts that tell them apart.
    ///
    /// The AppImage runtime exports `APPIMAGE` -- the path of the file it is
    /// running -- and nothing else in a Linux desktop does. Without it, the
    /// question is where the binary lives: a path under `/usr` was put there by
    /// a package, anything else was put there by a person.
    pub fn classify(appimage: Option<&OsStr>, executable: Option<&Path>) -> Target {
        if let Some(path) = appimage.filter(|path| !path.is_empty()) {
            return Target::AppImage(PathBuf::from(path));
        }
        match executable {
            Some(path) if path.starts_with("/usr") => Target::Package,
            _ => Target::Build,
        }
    }

    /// [`Target::classify`] for this process.
    pub fn detect() -> Target {
        let appimage = std::env::var_os("APPIMAGE");
        let executable = std::env::current_exe().ok();
        Target::classify(appimage.as_deref(), executable.as_deref())
    }

    /// Whether this copy may be replaced by a download.
    pub fn updates_itself(&self) -> bool {
        matches!(self, Target::AppImage(_))
    }
}

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// This copy is the newest published one.
    UpToDate,
    /// A newer AppImage is published, and the digest to check it by.
    Available { version: Version, asset: Asset },
    /// A newer release exists, but this copy cannot install it.
    NotAppImage { version: Version },
}

/// Compares a release with the running version.
///
/// The three answers are ordered by what a user needs to hear. Up to date comes
/// first, so a copy that is current never mentions packaging at all. Then a
/// newer release on a copy that updates itself. Then a newer release on a copy
/// that does not, which is the one case where the dialog has to say something
/// other than "restart".
///
/// A release whose AppImage asset is missing is treated as an older release:
/// there is nothing to install, and offering an install that cannot finish is
/// worse than saying the copy is current and trying again tomorrow.
pub fn verdict(current: &Version, release: &Release, target: &Target) -> Verdict {
    if release.version <= *current {
        return Verdict::UpToDate;
    }
    let Some(asset) = release.asset(ASSET).cloned() else {
        return Verdict::UpToDate;
    };
    if !target.updates_itself() {
        return Verdict::NotAppImage {
            version: release.version,
        };
    }
    Verdict::Available {
        version: release.version,
        asset,
    }
}

/// Whether the bytes hash to `expected`.
///
/// `expected` is bare hex, the form [`Release::parse`] normalises the feed's
/// `sha256:` prefix away to. An empty expectation is a failure: it means the
/// release published no digest, and a download nobody vouched for is not one to
/// run.
pub fn verify(bytes: &[u8], expected: &str) -> bool {
    if expected.len() != 64 {
        return false;
    }
    nn_core::hash::Hash::Sha256.digest(bytes).eq_ignore_ascii_case(expected)
}

/// What the editor remembers between runs: when it last asked, and which newer
/// version it has already offered.
///
/// The second field is what stops the program from asking the same question
/// every morning. A user who answered "Later" answered it for this version; the
/// next release may ask again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// The Unix time of the last completed check, or zero for never.
    pub checked: u64,
    /// The version the user has already been told about, if any.
    pub offered: Option<Version>,
}

impl State {
    /// The file the state is kept in, beside the settings.
    pub fn path() -> Option<PathBuf> {
        nn_core::paths::config_file("update.txt")
    }

    /// Reads the state, or a default one when there is none.
    ///
    /// A file that does not parse reads as a fresh one, which means one extra
    /// check the next time the editor starts and nothing worse. The alternative
    /// -- refusing to start because a cache file is malformed -- is a worse trade
    /// than one request.
    pub fn load() -> State {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .as_deref()
            .map(State::parse)
            .unwrap_or_default()
    }

    /// Reads `checked <unix>` and `offered <version>`, one per line.
    ///
    /// A line that is not one of those is skipped rather than refused, so a file
    /// from a future version does not stop this one from reading the rest.
    pub fn parse(text: &str) -> State {
        let mut state = State::default();
        for line in text.lines() {
            let mut fields = line.split_whitespace();
            match fields.next() {
                Some("checked") => {
                    state.checked =
                        fields.next().and_then(|at| at.parse().ok()).unwrap_or(0);
                }
                Some("offered") => {
                    state.offered = fields.next().and_then(Version::parse);
                }
                _ => {}
            }
        }
        state
    }

    /// The file's text, one field per line.
    pub fn render(&self) -> String {
        let mut text = format!("checked {}\n", self.checked);
        if let Some(offered) = self.offered {
            text.push_str(&format!("offered {offered}\n"));
        }
        text
    }

    /// Writes the state, ignoring a read-only home directory.
    pub fn save(&self) {
        if let Some(path) = Self::path() {
            nn_core::paths::write(&path, &self.render());
        }
    }

    /// Whether a check is due at `now`, given the interval.
    ///
    /// A clock that went backwards reads as due: the state is a convenience, and
    /// a machine whose time was set wrong should still be able to check when the
    /// user asks. The rate limit that matters -- GitHub's, sixty requests an hour
    /// per address -- is nowhere near one request a day.
    pub fn due(&self, now: u64) -> bool {
        if self.checked == 0 || now < self.checked {
            return true;
        }
        now - self.checked >= INTERVAL.as_secs()
    }
}

/// The current Unix time, or zero when the clock is before the epoch.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// The whole check: fetch the feed, read it, compare it.
///
/// Split from [`verdict`] so that the comparison is testable without a network
/// and the network is one call the caller can put on a thread.
pub fn check(current: &Version, target: &Target) -> Result<Verdict, String> {
    let body = fetch(FEED)?;
    let release = Release::parse(&body)?;
    Ok(verdict(current, &release, target))
}

/// The body at `url`, as text.
pub fn fetch(url: &str) -> Result<String, String> {
    let bytes = download(url, |_| {})?;
    String::from_utf8(bytes).map_err(|_| "the answer was not text".to_string())
}

/// The bytes at `url`, reporting how many have arrived so far.
///
/// One downloader at a time, tried in order: `curl` is on every desktop that has
/// a shell, `wget` is on the ones that do not, and a machine with neither is
/// told which one to install rather than left with a check that never answers.
pub fn download(
    url: &str,
    mut progress: impl FnMut(u64),
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    let mut read = |stream: &mut dyn Read, bytes: &mut Vec<u8>| -> Result<(), String> {
        loop {
            let got = stream
                .read(&mut chunk)
                .map_err(|err| format!("could not read the download: {err}"))?;
            if got == 0 {
                return Ok(());
            }
            bytes.extend_from_slice(&chunk[..got]);
            progress(bytes.len() as u64);
        }
    };
    for (program, args) in [
        ("curl", vec!["-fsSL", "--max-time", "300", url]),
        // The same deadline as curl, because the fallback is the path a machine
        // without curl takes and it had none: a connection that never answered
        // left the updater waiting for the length of the session, with the box
        // that said it was checking still on screen.
        (
            "wget",
            vec!["-q", "-T", "300", "-t", "1", "-O", "-", url],
        ),
    ] {
        let spawned = std::process::Command::new(program)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(format!("could not run {program}: {err}")),
        };
        let Some(mut stdout) = child.stdout.take() else {
            return Err(format!("{program} gave no output"));
        };
        let result = read(&mut stdout, &mut bytes);
        let output = child
            .wait_with_output()
            .map_err(|err| format!("{program} did not finish: {err}"))?;
        if let Err(reason) = result {
            return Err(reason);
        }
        if !output.status.success() {
            let said = String::from_utf8_lossy(&output.stderr);
            let said = said.trim();
            return Err(if said.is_empty() {
                format!("{program} failed ({})", output.status)
            } else {
                // The first line is the error; the rest is curl's own advice.
                said.lines().next().unwrap_or(said).to_string()
            });
        }
        return Ok(bytes);
    }
    Err("no downloader: install curl or wget".to_string())
}

/// Puts `bytes` where `image` is.
///
/// The write goes to a temporary name in the same directory and the rename
/// follows, so a failure leaves the old file whole and a success is one
/// directory entry changing atomically. The temporary name starts with a dot so
/// that a file left behind by a crash is hidden in a listing rather than
/// offered as a second editor.
///
/// A symlink is resolved first: a user whose `npp` is a link to the image
/// expects the image to be replaced, not the link to become a copy of it.
pub fn install(image: &Path, bytes: &[u8]) -> Result<(), String> {
    let image = std::fs::canonicalize(image).unwrap_or_else(|_| image.to_path_buf());
    let directory = image.parent().unwrap_or(Path::new("."));
    let name = image
        .file_name()
        .ok_or_else(|| format!("{} is not a file name", image.display()))?;
    let temporary = directory.join(format!(".{}.new", name.to_string_lossy()));
    // Flushed to the disk before the rename, and taken away when anything after
    // the write fails: a temporary that is left half-written is a dotfile the
    // reader never sees, and a rename over the editor after a partial write is a
    // broken editor that a crash at the wrong moment would present as whole.
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&temporary)
            .map_err(|err| format!("could not write {}: {err}", temporary.display()))?;
        let written = file
            .write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|err| format!("could not write {}: {err}", temporary.display()));
        if let Err(reason) = written {
            let _ = std::fs::remove_file(&temporary);
            return Err(reason);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::Permissions::from_mode(0o755);
        if let Err(err) = std::fs::set_permissions(&temporary, mode) {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("could not make it executable: {err}"));
        }
    }
    if let Err(err) = std::fs::rename(&temporary, &image) {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("could not replace {}: {err}", image.display()));
    }
    Ok(())
}

/// `bytes` as a sentence says a size.
pub fn megabytes(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= MB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else {
        format!("{} KB", bytes / 1024)
    }
}

/// How far a download has got, as a percentage.
///
/// Zero total means the release did not say how big the file is, and a
/// percentage of an unknown is not a number: the answer is zero, and the caller
/// shows the bytes instead.
pub fn percent(got: u64, total: u64) -> u64 {
    if total == 0 {
        return 0;
    }
    (got.saturating_mul(100) / total).min(100)
}

// ---- sentences ------------------------------------------------------------

/// "Neko++ 0.7.3 is the newest version."
pub fn up_to_date(current: &Version) -> String {
    format!("Neko++ {current} is the newest version.")
}

/// "Neko++ 0.7.4 is available. You have 0.7.3."
pub fn available(current: &Version, version: &Version, size: u64) -> String {
    format!(
        "Neko++ {version} is available. You have {current}. \
         The download is {}.",
        megabytes(size)
    )
}

/// What a copy installed by a package manager is told.
pub fn not_appimage(version: &Version) -> String {
    format!(
        "Neko++ {version} is available, but this copy was installed as a \
         package and is updated by the package manager. See {PAGE}"
    )
}

/// "Downloading Neko++ 0.7.4: 4.2 MB of 9.8 MB (43%)."
pub fn downloading(version: &Version, got: u64, total: u64) -> String {
    if total == 0 {
        return format!(
            "Downloading Neko++ {version}: {}.",
            megabytes(got)
        );
    }
    format!(
        "Downloading Neko++ {version}: {} of {} ({}%).",
        megabytes(got),
        megabytes(total),
        percent(got, total)
    )
}

/// "Neko++ 0.7.4 is installed."
pub fn installed(version: &Version) -> String {
    format!(
        "Neko++ {version} is installed. Close this window and start Neko++ \
         again to use it."
    )
}

/// "Neko++ was not updated: ..."
pub fn failed(reason: &str) -> String {
    format!("Neko++ was not updated: {reason}")
}

/// `text` broken into lines of at most `width` characters, at spaces.
///
/// The many sentences above are longer than a dialog is wide, and a box is
/// measured by its longest line: one sentence on one line would make the box
/// wider than the window it is centred in. Words longer than the width -- an
/// address, a path -- are left whole and overflow, because breaking them would
/// name a file that does not exist.
pub fn wrapped(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if line.is_empty() {
            line.push_str(word);
        } else if line.chars().count() + 1 + word.chars().count() <= width {
            line.push(' ');
            line.push_str(word);
        } else {
            lines.push(std::mem::take(&mut line));
            line.push_str(word);
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

// ---- the flow -------------------------------------------------------------

/// One step of a job, as the thread that runs it reports it.
#[derive(Debug)]
pub enum Message {
    /// The check finished: the verdict, or why the feed could not be read.
    Checked(Result<Verdict, String>),
    /// Bytes have arrived: how many so far.
    Progress(u64),
    /// The install finished: the version now on disk, or why it is not there.
    Installed(Result<Version, String>),
}

/// Where a check or an install has got to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// Nothing has been asked yet.
    Idle,
    /// The feed is being read.
    Checking,
    /// This copy is the newest one.
    UpToDate,
    /// A newer AppImage is published and the digest to check it by is known.
    Available { version: Version, asset: Asset },
    /// The bytes are on their way, and how many of how many.
    Downloading { version: Version, got: u64, total: u64 },
    /// The bytes were checked and are in place.
    Installed(Version),
    /// A newer release exists, but this copy is a package manager's.
    NotAppImage(Version),
    /// Something went wrong, in one sentence.
    Problem(String),
}

/// The update, as both front-ends drive it.
///
/// The thread, the channel and the state file are here rather than in each
/// shell, for the reason [`crate`]'s documentation gives for everything else: a
/// second copy of this would drift, and a drifting updater is one that replaces
/// the wrong file. A front-end's part is [`Flow::body`] and [`Flow::question`]
/// -- what to put in the box -- and calling [`Flow::pump`] on every frame.
///
/// `wake` is how a thread that has news interrupts an event loop that is asleep
/// in `poll`. The window passes a closure that sends its own event; the terminal
/// passes nothing at all, because its loop already wakes twenty times a second
/// for the clock.
pub struct Flow {
    current: Version,
    target: Target,
    state: State,
    phase: Phase,
    /// The thread in flight, or `None` when nothing is running.
    job: Option<std::sync::mpsc::Receiver<Message>>,
    wake: std::sync::Arc<dyn Fn() + Send + Sync>,
}

impl Flow {
    /// A flow for this build on this copy, with the state read from disk.
    pub fn new(
        current: Version,
        target: Target,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Flow {
        Flow::with_state(current, target, State::load(), wake)
    }

    /// [`Flow::new`] with the state given rather than read, for a test.
    pub fn with_state(
        current: Version,
        target: Target,
        state: State,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Flow {
        Flow {
            current,
            target,
            state,
            phase: Phase::Idle,
            job: None,
            wake: std::sync::Arc::new(wake),
        }
    }

    /// The version this build is.
    pub fn current(&self) -> Version {
        self.current
    }

    /// Which kind of copy is running.
    pub fn target(&self) -> &Target {
        &self.target
    }

    /// Where the flow has got to.
    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// The remembered state, for the caller that wants to read `checked`.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// Whether a thread is in flight.
    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Checking | Phase::Downloading { .. })
    }

    /// Whether the automatic check should run at startup.
    ///
    /// A copy that cannot update itself never asks, and a copy that asked
    /// yesterday does not ask again today. `Idle` is required as well: a startup
    /// check that ran twice would be two requests for one answer.
    pub fn may_check(&self) -> bool {
        self.target.updates_itself()
            && matches!(self.phase, Phase::Idle)
            && self.state.due(now())
    }

    /// Whether the user has already been told about the version on offer.
    pub fn offered(&self) -> bool {
        match &self.phase {
            Phase::Available { version, .. } | Phase::NotAppImage(version) => {
                self.state.offered == Some(*version)
            }
            _ => false,
        }
    }

    /// Records that the version on offer has been shown, so it is not shown
    /// again on the next start.
    pub fn mark_offered(&mut self) {
        let version = match &self.phase {
            Phase::Available { version, .. } | Phase::NotAppImage(version) => *version,
            _ => return,
        };
        if self.state.offered == Some(version) {
            return;
        }
        self.state.offered = Some(version);
        self.state.save();
    }

    /// Starts the check, unless a thread is already in flight.
    ///
    /// Returns whether it started, which is what tells a caller to wait rather
    /// than to open a second `curl`.
    pub fn start_check(&mut self) -> bool {
        if self.busy() {
            return false;
        }
        let current = self.current;
        let target = self.target.clone();
        let (sender, job) = std::sync::mpsc::channel();
        let wake = std::sync::Arc::clone(&self.wake);
        let spawned = std::thread::Builder::new()
            .name("npp-update".to_string())
            .spawn(move || {
                let verdict = check(&current, &target);
                let _ = sender.send(Message::Checked(verdict));
                wake();
            });
        match spawned {
            Ok(_) => {
                self.job = Some(job);
                self.phase = Phase::Checking;
                true
            }
            Err(err) => {
                self.phase = Phase::Problem(format!("could not start the check: {err}"));
                false
            }
        }
    }

    /// Starts the install of the version on offer, unless one is in flight.
    ///
    /// The download, the digest check and the swap are one job rather than
    /// three: a half-installed program is the one outcome there is no use for,
    /// and the bytes are kept in memory until the digest has passed, so a
    /// download that fails its check writes nothing at all.
    pub fn start_install(&mut self) -> bool {
        if self.busy() {
            return false;
        }
        let (version, asset) = match &self.phase {
            Phase::Available { version, asset } => (*version, asset.clone()),
            _ => return false,
        };
        let image = match &self.target {
            Target::AppImage(image) => image.clone(),
            _ => return false,
        };
        let total = asset.size;
        let (sender, job) = std::sync::mpsc::channel();
        let wake = std::sync::Arc::clone(&self.wake);
        let spawned = std::thread::Builder::new()
            .name("npp-update-install".to_string())
            .spawn(move || {
                let outcome = download(&asset.url, |got| {
                    let _ = sender.send(Message::Progress(got));
                    wake();
                });
                let outcome = outcome.and_then(|bytes| {
                    if !verify(&bytes, &asset.sha256) {
                        return Err(format!(
                            "the download did not match the published SHA-256 \
                             ({} in {} bytes)",
                            asset.sha256,
                            bytes.len()
                        ));
                    }
                    install(&image, &bytes)
                });
                let _ = sender.send(Message::Installed(outcome.map(|()| version)));
                wake();
            });
        match spawned {
            Ok(_) => {
                self.job = Some(job);
                self.phase = Phase::Downloading {
                    version,
                    got: 0,
                    total,
                };
                true
            }
            Err(err) => {
                self.phase = Phase::Problem(format!("could not start the install: {err}"));
                false
            }
        }
    }

    /// Reads whatever the thread has said since the last frame.
    ///
    /// Returns whether anything changed, which is what a caller uses to decide
    /// whether the box has to be laid out again: a download reports every 64 KB,
    /// and re-shaping a buffer that many times a second for a percentage the
    /// reader cannot see change is work for nothing. The percentage is compared
    /// rather than the byte count for that reason.
    pub fn pump(&mut self) -> bool {
        let mut changed = false;
        loop {
            let next = match self.job.as_ref() {
                Some(job) => job.try_recv(),
                None => break,
            };
            match next {
                Ok(Message::Progress(got)) => {
                    if let Phase::Downloading { got: seen, total, .. } = &mut self.phase {
                        let before = percent(*seen, *total);
                        *seen = got;
                        changed |= percent(*seen, *total) != before;
                    }
                }
                Ok(Message::Checked(verdict)) => {
                    self.job = None;
                    self.state.checked = now();
                    self.state.save();
                    self.phase = match verdict {
                        Ok(Verdict::UpToDate) => Phase::UpToDate,
                        Ok(Verdict::Available { version, asset }) => {
                            Phase::Available { version, asset }
                        }
                        Ok(Verdict::NotAppImage { version }) => {
                            Phase::NotAppImage(version)
                        }
                        Err(reason) => Phase::Problem(reason),
                    };
                    changed = true;
                }
                Ok(Message::Installed(outcome)) => {
                    self.job = None;
                    self.phase = match outcome {
                        Ok(version) => Phase::Installed(version),
                        Err(reason) => Phase::Problem(reason),
                    };
                    changed = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.job = None;
                    break;
                }
            }
        }
        changed
    }

    /// The question to put up, when there is one to answer.
    ///
    /// Only an installable release asks: everything else is a statement, and a
    /// statement goes in [`Flow::body`]. The answers are in Notepad++'s order --
    /// the safe one first, so Enter is not the command that replaces a program.
    pub fn question(&self) -> Option<(String, Vec<&'static str>)> {
        match &self.phase {
            Phase::Available { version, asset } => Some((
                available(&self.current, version, asset.size),
                vec!["Install", "Later"],
            )),
            _ => None,
        }
    }

    /// The lines a box shows when there is nothing to answer.
    pub fn body(&self) -> Vec<String> {
        match &self.phase {
            Phase::Idle => vec!["Check the release page for a newer Neko++.".to_string()],
            Phase::Checking => vec!["Checking the release page...".to_string()],
            Phase::UpToDate => vec![up_to_date(&self.current)],
            Phase::NotAppImage(version) => wrapped(&not_appimage(version), 58),
            Phase::Downloading {
                version,
                got,
                total,
            } => vec![downloading(version, *got, *total)],
            Phase::Installed(version) => wrapped(&installed(version), 58),
            Phase::Problem(reason) => wrapped(&failed(reason), 58),
            // The question carries its own sentence; the body is what is left
            // when there is no question, and a caller that has one does not ask
            // for this.
            Phase::Available { version, asset } => {
                wrapped(&available(&self.current, version, asset.size), 58)
            }
        }
    }

    /// The one line the status bar shows, when there is something to say.
    ///
    /// Every phase that ends a job says so here as well as in the box, because
    /// the box is a thing the user can dismiss: a download that finished after
    /// the dialog was closed must not finish silently.
    pub fn status(&self) -> Option<String> {
        match &self.phase {
            Phase::UpToDate => Some(up_to_date(&self.current)),
            Phase::Available { version, .. } => Some(format!(
                "Neko++ {version} is available: Help > Check for Updates..."
            )),
            Phase::Installed(version) => Some(format!(
                "Neko++ {version} is installed: restart Neko++ to use it"
            )),
            Phase::Problem(reason) => Some(failed(reason)),
            Phase::NotAppImage(version) => {
                Some(format!("Neko++ {version} is available: update the package"))
            }
            Phase::Idle | Phase::Checking | Phase::Downloading { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape GitHub answers with, cut to the fields this module reads.
    const FEED_BODY: &str = r#"{
        "tag_name": "v0.7.4",
        "name": "0.7.4",
        "assets": [
            {
                "name": "npp_0.7.4-1_amd64.deb",
                "size": 6610492,
                "digest": "sha256:0db2b03b1742c7929efb4d99c524ef8c8bf16bd770a2aed02410efba24f8abb0",
                "browser_download_url": "https://example.invalid/npp_0.7.4-1_amd64.deb"
            },
            {
                "name": "npp-x86_64.AppImage",
                "size": 9767416,
                "digest": "sha256:2e7c9ec9293d9d4342937a7ac35671a250e8116d4c60f3477ed27e614e6ae175",
                "browser_download_url": "https://example.invalid/npp-x86_64.AppImage"
            }
        ]
    }"#;

    fn current() -> Version {
        Version::parse(CURRENT).expect("the crate's version")
    }

    fn appimage() -> Target {
        Target::AppImage(PathBuf::from("/tmp/npp-x86_64.AppImage"))
    }

    #[test]
    fn a_version_reads_with_or_without_a_v_and_compares_by_number() {
        assert_eq!(
            Version::parse("v0.7.3"),
            Some(Version {
                major: 0,
                minor: 7,
                patch: 3
            })
        );
        assert_eq!(Version::parse("0.7"), Version::parse("0.7.0"));
        assert_eq!(Version::parse("0.7.3-rc1"), Version::parse("0.7.3"));
        // Ten is newer than nine, which string order gets backwards.
        assert!(Version::parse("0.7.10") > Version::parse("0.7.9"));
        assert_eq!(Version::parse("0.7.3").unwrap().text(), "0.7.3");
        // Not versions at all.
        for text in ["", "v", "x.y.z", "1.2.3.4", "10.0.0.1", "1.", ".1"] {
            assert_eq!(Version::parse(text), None, "{text}");
        }
    }

    #[test]
    fn the_feed_is_read_into_a_release_with_its_digest() {
        let release = Release::parse(FEED_BODY).expect("the feed");
        assert_eq!(release.tag, "v0.7.4");
        assert_eq!(release.version.text(), "0.7.4");
        assert_eq!(release.assets.len(), 2);
        let asset = release.asset(ASSET).expect("the AppImage");
        assert_eq!(asset.size, 9_767_416);
        assert_eq!(
            asset.sha256,
            "2e7c9ec9293d9d4342937a7ac35671a250e8116d4c60f3477ed27e614e6ae175"
        );
        assert!(asset.url.ends_with("npp-x86_64.AppImage"));
        assert_eq!(asset.size_text(), "9.3 MB");
    }

    #[test]
    fn a_feed_that_is_an_error_says_what_github_said() {
        let limited = r#"{"message": "API rate limit exceeded"}"#;
        let error = Release::parse(limited).expect_err("an error body");
        assert!(error.contains("API rate limit exceeded"), "{error}");
        let untagged = r#"{"assets": []}"#;
        assert!(Release::parse(untagged).is_err());
        assert!(Release::parse("not json").is_err());
        // A tag that is not a version names itself in the refusal.
        let odd = r#"{"tag_name": "nightly", "assets": []}"#;
        let error = Release::parse(odd).expect_err("not a version");
        assert!(error.contains("nightly"), "{error}");
    }

    #[test]
    fn an_asset_without_a_usable_digest_comes_back_with_no_digest() {
        let body = r#"{
            "tag_name": "v9.9.9",
            "assets": [{
                "name": "npp-x86_64.AppImage",
                "size": 10,
                "digest": "md5:abc",
                "browser_download_url": "https://example.invalid/x"
            }]
        }"#;
        let release = Release::parse(body).expect("the feed");
        assert_eq!(release.asset(ASSET).unwrap().sha256, "");
        // Which is a refusal: no digest is not any digest.
        assert!(!verify(b"anything", ""));
    }

    #[test]
    fn a_newer_release_is_offered_to_an_appimage_and_a_package_is_not() {
        let release = Release::parse(FEED_BODY).expect("the feed");
        let answer = verdict(&Version::parse("0.7.3").unwrap(), &release, &appimage());
        match answer {
            Verdict::Available { version, asset } => {
                assert_eq!(version.text(), "0.7.4");
                assert_eq!(asset.name, ASSET);
            }
            other => panic!("expected an available release, got {other:?}"),
        }
        let package = Target::Package;
        assert_eq!(
            verdict(&Version::parse("0.7.3").unwrap(), &release, &package),
            Verdict::NotAppImage {
                version: Version::parse("0.7.4").unwrap()
            }
        );
        // The same version as the running one is not news, whatever the target.
        assert_eq!(
            verdict(&release.version, &release, &appimage()),
            Verdict::UpToDate
        );
        assert_eq!(
            verdict(&Version::parse("0.8.0").unwrap(), &release, &appimage()),
            Verdict::UpToDate
        );
    }

    #[test]
    fn a_release_without_an_appimage_asset_offers_nothing() {
        let body = r#"{"tag_name": "v9.9.9", "assets": []}"#;
        let release = Release::parse(body).expect("the feed");
        assert_eq!(
            verdict(&Version::parse("0.7.3").unwrap(), &release, &appimage()),
            Verdict::UpToDate
        );
    }

    #[test]
    fn a_copy_knows_which_kind_it_is() {
        let image = OsStr::new("/home/me/Apps/npp-x86_64.AppImage");
        assert_eq!(
            Target::classify(Some(image), Some(Path::new("/tmp/x"))),
            Target::AppImage(PathBuf::from(image))
        );
        // An empty APPIMAGE is what a sandbox that clears the variable exports.
        assert_eq!(
            Target::classify(Some(OsStr::new("")), Some(Path::new("/usr/bin/npp"))),
            Target::Package
        );
        assert_eq!(
            Target::classify(None, Some(Path::new("/usr/bin/npp"))),
            Target::Package
        );
        assert_eq!(
            Target::classify(None, Some(Path::new("/opt/DEV/nn/target/debug/npp"))),
            Target::Build
        );
        assert_eq!(Target::classify(None, None), Target::Build);
        assert!(appimage().updates_itself());
        assert!(!Target::Package.updates_itself());
        assert!(!Target::Build.updates_itself());
    }

    #[test]
    fn a_digest_is_the_one_the_bytes_hash_to() {
        // The published digest for the empty string, which is the one value a
        // table can be checked against.
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert!(verify(b"", empty));
        assert!(verify(b"", &empty.to_ascii_uppercase()));
        assert!(!verify(b"x", empty));
        // Any length but sixty-four is refused before hashing.
        assert!(!verify(b"", "e3b0c442"));
    }

    #[test]
    fn the_state_round_trips_and_decides_when_to_ask_again() {
        let state = State {
            checked: 1_700_000_000,
            offered: Version::parse("0.7.4"),
        };
        assert_eq!(State::parse(&state.render()), state);
        // A file with a line this version does not know is still read.
        let mixed = "future yes\nchecked 10\noffered v0.7.5\n";
        let parsed = State::parse(mixed);
        assert_eq!(parsed.checked, 10);
        assert_eq!(parsed.offered, Version::parse("0.7.5"));
        // Never checked is always due; a check inside the interval is not.
        assert!(State::default().due(1_700_000_000));
        let checked = State {
            checked: 1_700_000_000,
            offered: None,
        };
        assert!(!checked.due(1_700_000_000 + INTERVAL.as_secs() - 1));
        assert!(checked.due(1_700_000_000 + INTERVAL.as_secs()));
        // A clock that went backwards reads as due rather than as a reason to
        // wait for the future to arrive.
        assert!(checked.due(1_600_000_000));
    }

    #[test]
    fn installing_replaces_the_file_whole_and_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join("npp-update-install");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let image = dir.join("npp-x86_64.AppImage");
        std::fs::write(&image, b"old build").expect("the old build");

        install(&image, b"new build").expect("the install");
        assert_eq!(std::fs::read(&image).unwrap(), b"new build");
        // The temporary name is gone: a file left behind would be a second copy
        // of a 10 MB program in the user's home directory.
        let leftovers: Vec<String> = std::fs::read_dir(&dir)
            .expect("the directory")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name != "npp-x86_64.AppImage")
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&image).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755, "the new build has to be runnable");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn installing_into_a_directory_that_is_not_there_fails_with_the_reason() {
        let image = Path::new("/nonexistent-npp/npp-x86_64.AppImage");
        let error = install(image, b"bytes").expect_err("no such directory");
        assert!(error.contains("could not write"), "{error}");
    }

    #[test]
    fn a_size_and_a_percentage_read_the_way_a_sentence_needs_them() {
        assert_eq!(megabytes(9_767_416), "9.3 MB");
        assert_eq!(megabytes(512 * 1024), "512 KB");
        assert_eq!(megabytes(0), "0 KB");
        assert_eq!(percent(0, 10), 0);
        assert_eq!(percent(5, 10), 50);
        assert_eq!(percent(10, 10), 100);
        // More than the release said is still 100%: a progress bar cannot pass
        // its own end, and curl may know better than the feed did.
        assert_eq!(percent(11, 10), 100);
        // A size the feed did not give is not a percentage of anything.
        assert_eq!(percent(5, 0), 0);
    }

    #[test]
    fn the_sentences_name_both_versions_and_the_size() {
        let current = Version::parse("0.7.3").unwrap();
        let newer = Version::parse("0.7.4").unwrap();
        assert_eq!(
            up_to_date(&current),
            "Neko++ 0.7.3 is the newest version."
        );
        let offered = available(&current, &newer, 9_767_416);
        assert!(offered.contains("0.7.4"), "{offered}");
        assert!(offered.contains("0.7.3"), "{offered}");
        assert!(offered.contains("9.3 MB"), "{offered}");
        let package = not_appimage(&newer);
        assert!(package.contains("package manager"), "{package}");
        assert!(package.contains(PAGE), "{package}");
        let progress = downloading(&newer, 4_194_304, 9_767_416);
        assert!(progress.contains("4.0 MB of 9.3 MB (42%)"), "{progress}");
        // No total, no percentage.
        let unknown = downloading(&newer, 4_194_304, 0);
        assert!(!unknown.contains('%'), "{unknown}");
        let done = installed(&newer);
        assert!(done.contains("0.7.4"), "{done}");
        assert!(failed("no downloader: install curl or wget").contains("curl"));
    }

    /// The one test that needs the network, and the only one that is ignored.
    ///
    /// Run it by hand after touching anything in this module:
    /// `cargo test -p nn-shared -- --ignored the_release_page`.
    #[test]
    #[ignore]
    fn the_release_page_answers_and_names_a_version() {
        let target = Target::AppImage(PathBuf::from("/tmp/npp-x86_64.AppImage"));
        match check(&current_version(), &target).expect("the feed") {
            Verdict::UpToDate => {}
            Verdict::Available { version, asset } => {
                assert!(version > current_version());
                assert_eq!(asset.name, ASSET);
                assert_eq!(asset.sha256.len(), 64);
            }
            Verdict::NotAppImage { .. } => panic!("an AppImage is given"),
        }
    }

    /// The download, the digest and the size, against the real release.
    ///
    /// This is the test that would have caught a `curl` invocation that did not
    /// follow a redirect: GitHub answers the asset URL with a 302, and a
    /// downloader without `-L` reads the redirect's body instead of the file.
    #[test]
    #[ignore]
    fn the_published_appimage_downloads_and_matches_its_digest() {
        let body = fetch(FEED).expect("the feed");
        let release = Release::parse(&body).expect("the release");
        let asset = release.asset(ASSET).expect("the AppImage asset");
        let bytes = download(&asset.url, |_| {}).expect("the download");
        assert_eq!(bytes.len() as u64, asset.size, "the size the feed gave");
        assert!(verify(&bytes, &asset.sha256), "the digest the feed gave");
    }

    /// The whole job, over a file, against the real release.
    ///
    /// The one test that proves what a user does: a check finds the release, the
    /// download is checked against the digest, and the bytes land where the image
    /// was. It downloads ten megabytes, which is why it is ignored.
    #[test]
    #[ignore]
    fn a_flow_checks_downloads_and_installs_over_a_copy_of_the_image() {
        let dir = std::env::temp_dir().join("npp-update-flow");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let image = dir.join("npp-x86_64.AppImage");
        std::fs::write(&image, b"an old build").expect("the old build");

        // A version older than the release, so the check has something to say
        // whatever the release is today.
        let mut flow = Flow::with_state(
            Version::parse("0.7.0").unwrap(),
            Target::AppImage(image.clone()),
            State::default(),
            || {},
        );
        assert!(flow.start_check());
        let waited = std::time::Instant::now();
        while flow.busy() && waited.elapsed() < std::time::Duration::from_secs(120) {
            flow.pump();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let (version, asset) = match flow.phase() {
            Phase::Available { version, asset } => (*version, asset.clone()),
            other => panic!("expected an available release, got {other:?}"),
        };
        assert!(flow.start_install());
        let waited = std::time::Instant::now();
        while flow.busy() && waited.elapsed() < std::time::Duration::from_secs(300) {
            flow.pump();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(
            flow.phase(),
            &Phase::Installed(version),
            "the install finished"
        );
        let installed = std::fs::read(&image).expect("the new image");
        assert_eq!(installed.len() as u64, asset.size);
        assert!(verify(&installed, &asset.sha256), "the file on disk");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn this_build_knows_its_own_version() {
        // `current()` would panic if the crate's version were not one, which is
        // what makes every test above a check on the real number.
        assert_eq!(current().text(), CURRENT);
    }

    #[test]
    fn a_long_sentence_is_wrapped_at_a_space_and_not_inside_a_word() {
        let sentence = not_appimage(&Version::parse("0.7.4").unwrap());
        let lines = wrapped(&sentence, 58);
        assert!(lines.len() > 1, "{lines:?}");
        for line in &lines {
            assert!(line.chars().count() <= 58, "{line}");
        }
        // Wrapping is layout, not editing: the words come back in order.
        assert_eq!(lines.join(" "), sentence);
        // An address has no space to break at and is left whole rather than
        // broken into a name that is not an address.
        let address = "https://github.com/Stephane-U/nekopp/releases/latest";
        assert_eq!(wrapped(address, 10), vec![address.to_string()]);
        assert_eq!(wrapped("  ", 10), Vec::<String>::new());
    }

    /// A flow with the given state, on an AppImage and a build older than the
    /// release, with a `wake` that does nothing.
    fn a_flow(state: State) -> Flow {
        Flow::with_state(
            Version::parse("0.7.3").unwrap(),
            appimage(),
            state,
            || {},
        )
    }

    #[test]
    fn a_flow_starts_idle_and_only_asks_for_a_copy_that_can_update_itself() {
        let flow = a_flow(State::default());
        assert_eq!(flow.phase(), &Phase::Idle);
        assert!(flow.may_check(), "never checked is always due");
        assert!(flow.body()[0].contains("Check the release page"));
        assert_eq!(flow.status(), None);
        // A package manager's copy never asks: it cannot act on the answer.
        let packaged = Flow::with_state(
            Version::parse("0.7.3").unwrap(),
            Target::Package,
            State::default(),
            || {},
        );
        assert!(!packaged.may_check());
        // And a copy that checked a minute ago waits for the interval.
        let checked = State {
            checked: now(),
            offered: None,
        };
        assert!(!a_flow(checked).may_check());
    }

    #[test]
    fn a_newer_release_is_a_question_and_being_current_is_a_statement() {
        let newer = Version::parse("0.7.4").unwrap();
        let mut flow = a_flow(State::default());
        flow.phase = Phase::Available {
            version: newer,
            asset: Release::parse(FEED_BODY)
                .expect("the feed")
                .asset(ASSET)
                .expect("the AppImage")
                .clone(),
        };
        let (question, answers) = flow.question().expect("a question");
        assert!(question.contains("0.7.4"), "{question}");
        assert_eq!(answers, vec!["Install", "Later"]);
        assert!(flow.status().unwrap().contains("0.7.4"));
        // Telling the user once is what stops the next start from asking again.
        assert!(!flow.offered());
        flow.mark_offered();
        assert!(flow.offered());
        assert_eq!(flow.state().offered, Some(newer));
        // Everything else is a statement, and a statement has no question.
        flow.phase = Phase::UpToDate;
        assert!(flow.question().is_none());
        assert!(flow.body()[0].contains("newest version"));
        flow.phase = Phase::NotAppImage(newer);
        assert!(flow.question().is_none());
        assert!(flow.body().len() > 1, "the sentence is wrapped");
        flow.phase = Phase::Installed(newer);
        assert!(flow.status().unwrap().contains("restart Neko++"));
        flow.phase = Phase::Problem("no downloader".to_string());
        assert!(flow.status().unwrap().contains("not updated"));
    }

    #[test]
    fn a_progress_message_only_reports_a_whole_percent_of_change() {
        let newer = Version::parse("0.7.4").unwrap();
        let mut flow = a_flow(State::default());
        let (sender, job) = std::sync::mpsc::channel();
        flow.job = Some(job);
        flow.phase = Phase::Downloading {
            version: newer,
            got: 0,
            total: 1000,
        };
        // 5 of 1000 is still zero percent, and re-laying out a box for a number
        // the reader cannot see change is work for nothing.
        sender.send(Message::Progress(5)).expect("sent");
        assert!(!flow.pump(), "no visible change");
        sender.send(Message::Progress(600)).expect("sent");
        assert!(flow.pump(), "sixty percent is a change");
        match flow.phase() {
            Phase::Downloading { got, .. } => assert_eq!(*got, 600),
            other => panic!("still downloading, got {other:?}"),
        }
        // The version is in the sentence, so the box says what is arriving.
        assert!(flow.body()[0].contains("0.7.4"), "{:?}", flow.body());
    }

    #[test]
    fn a_finished_check_records_when_and_what_it_found() {
        let mut flow = a_flow(State::default());
        let (sender, job) = std::sync::mpsc::channel();
        flow.job = Some(job);
        flow.phase = Phase::Checking;
        let before = now();
        sender
            .send(Message::Checked(Ok(Verdict::UpToDate)))
            .expect("sent");
        assert!(flow.pump());
        assert_eq!(flow.phase(), &Phase::UpToDate);
        assert!(flow.state().checked >= before, "the check is recorded");
        assert!(!flow.busy());
        // A feed that could not be read is a sentence, not a silence.
        let (sender, job) = std::sync::mpsc::channel();
        flow.job = Some(job);
        flow.phase = Phase::Checking;
        sender
            .send(Message::Checked(Err("no downloader".to_string())))
            .expect("sent");
        assert!(flow.pump());
        assert!(matches!(flow.phase(), Phase::Problem(_)));
    }

    #[test]
    fn an_install_that_failed_says_so_and_installs_nothing() {
        let newer = Version::parse("0.7.4").unwrap();
        let mut flow = a_flow(State::default());
        flow.phase = Phase::Available {
            version: newer,
            asset: Asset {
                name: ASSET.to_string(),
                url: "https://example.invalid/x".to_string(),
                size: 10,
                sha256: "0".repeat(64),
            },
        };
        let (sender, job) = std::sync::mpsc::channel();
        flow.job = Some(job);
        sender
            .send(Message::Installed(Err(
                "the download did not match the published SHA-256".to_string(),
            )))
            .expect("sent");
        assert!(flow.pump());
        match flow.phase() {
            Phase::Problem(reason) => assert!(reason.contains("SHA-256"), "{reason}"),
            other => panic!("a failure, got {other:?}"),
        }
        assert!(flow.status().unwrap().contains("not updated"));
    }
}
