//! Changing what is on the disk: copying, moving, renaming, trashing, deleting,
//! and taking it back.
//!
//! Each [`Job`] is a thread of its own, and can be stopped. What it promises:
//!
//! - nothing that is there is written over: a name that is taken is asked about,
//!   and what is replaced goes to the trash first;
//! - a file is whole or it is not there, once a job has ended;
//! - what is moved to another disk is taken away here only when every bit of it
//!   has been written there;
//! - a link is copied as a link, and never followed.

use std::collections::BTreeSet;
use std::fs::{self, File, Metadata};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::folder::{self, printable};
use crate::trash::{self, Trashed};

/// Something to do.
#[derive(Clone, Debug)]
pub enum Work {
    Copy {
        from: Vec<PathBuf>,
        to: PathBuf,
    },
    Move {
        from: Vec<PathBuf>,
        to: PathBuf,
    },
    Rename {
        from: PathBuf,
        to: PathBuf,
    },
    NewFolder(PathBuf),
    Trash(Vec<PathBuf>),
    /// For good. There is no undoing it.
    Delete(Vec<PathBuf>),
    Undo(Vec<Step>),
}

/// One thing that was done, and can be undone.
#[derive(Clone, Debug)]
pub enum Step {
    Moved { from: PathBuf, to: PathBuf },
    Made(PathBuf),
    Trashed(Trashed),
}

/// What to do about a name that is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Skip,
    KeepBoth,
    /// A folder over a folder is their contents together; anything else puts
    /// what was there in the trash.
    Replace,
    Stop,
}

/// A name that is taken.
#[derive(Clone, Debug)]
pub struct Question {
    /// What is there already.
    pub taken: PathBuf,
    /// Both are folders, so replacing is putting them together.
    pub folders: bool,
    /// What is there and what is coming, in a few words each.
    pub there: String,
    pub coming: String,
    /// The answer, and whether it is for every other question of the job.
    pub answer: Sender<(Answer, bool)>,
}

/// How far a job has come.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub name: String,
    pub done: u64,
    /// In bytes; 0 when it is not known or there is nothing to count.
    pub total: u64,
}

/// What came of a job.
#[derive(Debug, Default)]
pub struct Report {
    pub steps: Vec<Step>,
    /// What is new, for choosing it where it is shown.
    pub made: Vec<PathBuf>,
    pub problems: usize,
    /// The first of them, in words.
    pub problem: Option<String>,
    pub stopped: bool,
}

pub enum News {
    Asks(Question),
    Done(Report),
}

/// Work being done.
pub struct Job {
    pub verb: &'static str,
    pub undoing: bool,
    pub news: Receiver<News>,
    progress: Arc<Mutex<Progress>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Job {
    pub fn start(work: Work) -> Self {
        let (send, news) = channel();
        let progress = Arc::default();
        let stop = Arc::default();
        let verb = match work {
            Work::Copy { .. } => "Copying",
            Work::Move { .. } => "Moving",
            Work::Rename { .. } => "Renaming",
            Work::NewFolder(_) => "Making a folder",
            Work::Trash(_) => "Moving to the trash",
            Work::Delete(_) => "Deleting",
            Work::Undo(_) => "Undoing",
        };
        let undoing = matches!(work, Work::Undo(_));
        let mut worker = Worker {
            news: send,
            progress: Arc::clone(&progress),
            stop: Arc::clone(&stop),
            told: Instant::now(),
            counted: false,
            for_all: [None; 2],
            report: Report::default(),
        };
        let thread = std::thread::spawn(move || {
            worker.report.stopped = worker.run(work).is_err();
            let report = std::mem::take(&mut worker.report);
            // Nobody there to tell is a program that is closing.
            let _ = worker.news.send(News::Done(report));
            wake();
        });
        Self {
            verb,
            undoing,
            news,
            progress,
            stop,
            thread: Some(thread),
        }
    }

    pub fn progress(&self) -> Progress {
        lock(&self.progress).clone()
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Job {
    /// Stops it, and gives it a moment to take away the file it is half-way
    /// through. Not for ever: a share that is gone may never answer.
    fn drop(&mut self) {
        self.stop();
        // A question nobody will answer now: with its sender gone it is a stop.
        while self.news.try_recv().is_ok() {}
        let Some(thread) = self.thread.take() else {
            return;
        };
        let until = Instant::now() + Duration::from_secs(3);
        while !thread.is_finished() && Instant::now() < until {
            while self.news.try_recv().is_ok() {}
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn lock(progress: &Mutex<Progress>) -> std::sync::MutexGuard<'_, Progress> {
    progress.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wake() {
    if let Some(wake) = crate::tab::WAKE.get() {
        wake();
    }
}

/// The job is to end now: it was stopped, or there is no use going on.
struct Stop;

/// What a copy has made so far, and of what.
type Made = Vec<(PathBuf, PathBuf)>;

struct Worker {
    news: Sender<News>,
    progress: Arc<Mutex<Progress>>,
    stop: Arc<AtomicBool>,
    /// When the screen was last asked to look.
    told: Instant,
    /// Whether the total is known.
    counted: bool,
    /// What was answered for all the rest: about files, and about folders.
    for_all: [Option<Answer>; 2],
    report: Report,
}

impl Worker {
    fn run(&mut self, work: Work) -> Result<(), Stop> {
        match work {
            Work::Copy { from, to } => self.bring(&from, &to, false),
            Work::Move { from, to } => self.bring(&from, &to, true),
            Work::Rename { from, to } => {
                self.name(&from);
                match rename(&from, &to) {
                    Ok(()) => {
                        self.report.made.push(to.clone());
                        self.report.steps.push(Step::Moved { from, to });
                    }
                    Err(e) => self.problem(&from, &e),
                }
                Ok(())
            }
            Work::NewFolder(dir) => {
                match fs::create_dir(&dir) {
                    Ok(()) => {
                        self.report.made.push(dir.clone());
                        self.report.steps.push(Step::Made(dir));
                    }
                    Err(e) => self.problem(&dir, &e),
                }
                Ok(())
            }
            Work::Trash(paths) => {
                for path in paths {
                    self.go_on()?;
                    self.name(&path);
                    if let Err(e) = self.trash(&path) {
                        self.problem(&path, &e);
                    }
                }
                Ok(())
            }
            Work::Delete(paths) => {
                for path in paths {
                    self.go_on()?;
                    self.name(&path);
                    // The link itself, where it is one.
                    let gone = fs::symlink_metadata(&path).and_then(|meta| {
                        if meta.is_dir() {
                            fs::remove_dir_all(&path)
                        } else {
                            fs::remove_file(&path)
                        }
                    });
                    if let Err(e) = gone {
                        self.problem(&path, &e);
                    }
                }
                Ok(())
            }
            Work::Undo(steps) => {
                // Backwards, so that a name is free again before it is wanted.
                for step in steps.into_iter().rev() {
                    self.go_on()?;
                    self.undo(step)?;
                }
                Ok(())
            }
        }
    }

    fn undo(&mut self, step: Step) -> Result<(), Stop> {
        match step {
            Step::Moved { from, to } => {
                self.return_to(&to, &from)?;
            }
            // Into the trash and not gone: it may have been worked on since.
            Step::Made(path) => {
                self.name(&path);
                if let Err(e) = trash::put(&path) {
                    self.problem(&path, &e);
                }
            }
            Step::Trashed(Trashed { from, at, info }) => {
                if self.return_to(&at, &from)?
                    && let Some(info) = info
                {
                    // Left behind, it is a line in the trash about nothing.
                    let _ = fs::remove_file(info);
                }
            }
        }
        Ok(())
    }

    /// Moves something back, and says whether it did.
    fn return_to(&mut self, at: &Path, to: &Path) -> Result<bool, Stop> {
        self.name(to);
        // A folder that was emptied by a move is gone.
        if let Some(parent) = to.parent()
            && let Err(e) = fs::create_dir_all(parent)
        {
            self.problem(to, &e);
            return Ok(false);
        }
        let back = self.relocate(at, to)?;
        if back {
            self.report.made.push(to.to_path_buf());
        }
        Ok(back)
    }

    // ------------------------------------------------------ copying and moving

    /// Brings each of `from` into the folder `to`.
    fn bring(&mut self, from: &[PathBuf], to: &Path, take: bool) -> Result<(), Stop> {
        if !take {
            self.count(from)?;
        }
        for (i, path) in from.iter().enumerate() {
            self.go_on()?;
            let Some(name) = path.file_name() else {
                self.problem(path, &io::Error::other("it cannot be copied or moved"));
                continue;
            };
            if within(to, path) {
                self.problem(path, &io::Error::other("it cannot go inside itself"));
                continue;
            }
            let mut target = to.join(name);
            if same(path, &target) {
                if take {
                    continue;
                }
                // A copy beside the original can only have another name.
                target = free(&target);
            }
            if take && !self.counted && !same_disk(path, to) {
                self.count(&from[i..])?;
            }
            // The top of it is what is chosen afterwards.
            let brought = self.bring_as(path, target, take)?;
            self.report.made.extend(brought);
        }
        Ok(())
    }

    /// Brings `from` to the name `to`, or whatever is decided if that is taken.
    /// Says where it ended up, if it did.
    fn bring_as(
        &mut self,
        from: &Path,
        mut to: PathBuf,
        take: bool,
    ) -> Result<Option<PathBuf>, Stop> {
        self.go_on()?;
        if let Ok(there) = fs::symlink_metadata(&to) {
            let folders = there.is_dir() && fs::symlink_metadata(from).is_ok_and(|m| m.is_dir());
            match self.ask(from, &to, folders)? {
                Answer::Skip => return Ok(None),
                Answer::KeepBoth => to = free(&to),
                Answer::Replace if folders => {
                    return Ok(self.merge(from, &to, take)?.then_some(to));
                }
                Answer::Replace => {
                    // What is there may be a folder with `from` in it.
                    if within(from, &to) || same(from, &to) {
                        self.problem(from, &io::Error::other("it cannot replace that"));
                        return Ok(None);
                    }
                    return Ok(self.replace(from, &to, take)?.then_some(to));
                }
                Answer::Stop => return Err(Stop),
            }
        }
        let step = if take {
            self.relocate(from, &to)?.then(|| Step::Moved {
                from: from.to_path_buf(),
                to: to.clone(),
            })
        } else {
            self.duplicate(from, &to)?.then(|| Step::Made(to.clone()))
        };
        let done = step.is_some();
        self.report.steps.extend(step);
        Ok(done.then_some(to))
    }

    /// Puts `from` where `to` is, and `to` in the trash. The new one is made
    /// whole under another name first, so that there is always one of them.
    fn replace(&mut self, from: &Path, to: &Path, take: bool) -> Result<bool, Stop> {
        let waiting = free(to);
        let ready = if take {
            self.relocate(from, &waiting)?
        } else {
            self.duplicate(from, &waiting)?
        };
        if !ready {
            return Ok(false);
        }
        let swapped = self.trash(to).and_then(|()| rename(&waiting, to));
        // Where it ended up, whichever way that went, so that undo finds it.
        let at = if swapped.is_ok() { to } else { &waiting };
        self.report.steps.push(if take {
            Step::Moved {
                from: from.to_path_buf(),
                to: at.to_path_buf(),
            }
        } else {
            Step::Made(at.to_path_buf())
        });
        if let Err(e) = swapped {
            let name = printable(&waiting.file_name().unwrap_or_default().to_string_lossy());
            let e = io::Error::other(format!("{e}; the new one is “{name}”"));
            self.problem(to, &e);
        }
        Ok(true)
    }

    /// Brings what is in the folder `from` into the folder `to`.
    fn merge(&mut self, from: &Path, to: &Path, take: bool) -> Result<bool, Stop> {
        let names = match list(from) {
            Ok(names) => names,
            Err(e) => {
                self.problem(from, &e);
                return Ok(false);
            }
        };
        for name in names {
            self.bring_as(&from.join(&name), to.join(&name), take)?;
        }
        if take {
            // Only if it is empty, which it is not if anything was skipped.
            let _ = fs::remove_dir(from);
        }
        Ok(true)
    }

    /// Moves `from` to `to`, which is free. Says whether it did.
    fn relocate(&mut self, from: &Path, to: &Path) -> Result<bool, Stop> {
        self.name(from);
        match rename(from, to) {
            Ok(()) => return Ok(true),
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
            Err(e) => {
                self.problem(from, &e);
                return Ok(false);
            }
        }
        let problems = self.report.problems;
        let mut made = Made::new();
        let copied = self.copy_tree(from, to, true, &mut made);
        if copied.is_err() || self.report.problems > problems {
            // All of it is still where it was.
            unmake(made.iter().map(|(_, to)| to));
            return copied.map(|()| false);
        }
        // Only what was copied: something put there meanwhile stays.
        unmake(made.iter().map(|(from, _)| from));
        if fs::symlink_metadata(from).is_ok() {
            self.problem(
                from,
                &io::Error::other("copied, but not all of it could be taken away"),
            );
        }
        Ok(true)
    }

    /// Copies `from` to `to`, which is free. Says whether there is anything
    /// there now: parts that cannot be read are told of and left out.
    fn duplicate(&mut self, from: &Path, to: &Path) -> Result<bool, Stop> {
        let mut made = Made::new();
        let copied = self.copy_tree(from, to, false, &mut made);
        if copied.is_err() {
            unmake(made.iter().map(|(_, to)| to));
        }
        copied.map(|()| !made.is_empty())
    }

    /// Copies one thing and all that is in it, noting each part made.
    fn copy_tree(
        &mut self,
        from: &Path,
        to: &Path,
        safely: bool,
        made: &mut Made,
    ) -> Result<(), Stop> {
        self.go_on()?;
        self.name(from);
        let done = self.copy_one(from, to, safely, made)?;
        let Some(meta) = self.told_of(from, done)? else {
            return Ok(());
        };
        if meta.is_dir() {
            let names = list(from);
            for name in self.told_of(from, names)?.unwrap_or_default() {
                self.copy_tree(&from.join(&name), &to.join(&name), safely, made)?;
            }
            // Last: a folder may be one that cannot be written in, and writing
            // in it is what sets its time.
            let kept = keep_like(&meta, to);
            self.told_of(from, kept)?;
        }
        Ok(())
    }

    /// Copies one thing, and of a folder only itself.
    fn copy_one(
        &mut self,
        from: &Path,
        to: &Path,
        safely: bool,
        made: &mut Made,
    ) -> Result<io::Result<Metadata>, Stop> {
        let mut note = || made.push((from.to_path_buf(), to.to_path_buf()));
        let mut start = || {
            let meta = fs::symlink_metadata(from)?;
            let kind = meta.file_type();
            if kind.is_dir() {
                fs::create_dir(to)?;
                note();
            } else if kind.is_symlink() {
                link(&fs::read_link(from)?, to)?;
                note();
            } else if kind.is_file() {
                let source = File::open(from)?;
                let target = create(to)?;
                note();
                return Ok((meta, Some((source, target))));
            } else {
                // A pipe or a device: opening one can wait for ever.
                return Err(io::Error::other("it is not a file or a folder"));
            }
            Ok((meta, None))
        };
        let (meta, files) = match start() {
            Ok(started) => started,
            Err(e) => return Ok(Err(e)),
        };
        if let Some((source, target)) = files {
            let copied = self.pour(source, &target)?;
            let finished = copied
                .and_then(|()| if safely { target.sync_all() } else { Ok(()) })
                .and_then(|()| keep_like(&meta, to));
            if let Err(e) = finished {
                // Half a file is worse than none.
                drop(target);
                if fs::remove_file(to).is_ok() {
                    made.pop();
                }
                return Ok(Err(e));
            }
        }
        Ok(Ok(meta))
    }

    // shortcut: every byte goes through here, so a disk that can share them
    // between two files does not, and neither extended attributes nor holes
    // are kept; for when copying a large folder on btrfs or APFS is too slow.
    fn pour(&mut self, mut source: File, mut target: &File) -> Result<io::Result<()>, Stop> {
        let mut buffer = vec![0; 1 << 18];
        loop {
            self.go_on()?;
            let read = match source.read(&mut buffer) {
                Ok(0) => return Ok(Ok(())),
                Ok(read) => read,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Ok(Err(e)),
            };
            if let Err(e) = target.write_all(&buffer[..read]) {
                return Ok(Err(e));
            }
            lock(&self.progress).done += read as u64;
            self.tell();
        }
    }

    // ---------------------------------------------------------------- the rest

    fn trash(&mut self, path: &Path) -> io::Result<()> {
        self.report.steps.push(Step::Trashed(trash::put(path)?));
        Ok(())
    }

    fn go_on(&self) -> Result<(), Stop> {
        if self.stop.load(Ordering::Relaxed) {
            Err(Stop)
        } else {
            Ok(())
        }
    }

    fn ask(&mut self, from: &Path, taken: &Path, folders: bool) -> Result<Answer, Stop> {
        if let Some(answer) = self.for_all[usize::from(folders)] {
            return Ok(answer);
        }
        let (answer, hear) = channel();
        let question = Question {
            taken: taken.to_path_buf(),
            folders,
            there: described(taken),
            coming: described(from),
            answer,
        };
        self.news.send(News::Asks(question)).map_err(|_| Stop)?;
        wake();
        let (answer, for_all) = hear.recv().map_err(|_| Stop)?;
        if for_all {
            self.for_all[usize::from(folders)] = Some(answer);
        }
        Ok(answer)
    }

    /// Notes a failure and goes on, unless there is no use in that.
    fn told_of<T>(&mut self, path: &Path, result: io::Result<T>) -> Result<Option<T>, Stop> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(e) => {
                self.problem(path, &e);
                match e.kind() {
                    // Each of the thousand files after it would say the same.
                    io::ErrorKind::StorageFull
                    | io::ErrorKind::QuotaExceeded
                    | io::ErrorKind::ReadOnlyFilesystem => Err(Stop),
                    _ => Ok(None),
                }
            }
        }
    }

    fn problem(&mut self, path: &Path, e: &io::Error) {
        self.report.problems += 1;
        self.report.problem.get_or_insert_with(|| {
            let name = path.file_name().unwrap_or(path.as_os_str());
            format!("{}: {e}", printable(&name.to_string_lossy()))
        });
    }

    fn name(&mut self, path: &Path) {
        lock(&self.progress).name =
            printable(&path.file_name().unwrap_or_default().to_string_lossy());
        self.tell();
    }

    /// Has the screen look at how far it is, ten times a second at most.
    fn tell(&mut self) {
        if self.told.elapsed() >= Duration::from_millis(100) {
            self.told = Instant::now();
            wake();
        }
    }

    /// Adds up what there is to copy.
    fn count(&mut self, paths: &[PathBuf]) -> Result<(), Stop> {
        self.counted = true;
        let mut left = paths.to_vec();
        let mut total = 0;
        while let Some(path) = left.pop() {
            self.go_on()?;
            // What cannot be read is told of when it is copied.
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => {
                    let names = list(&path).unwrap_or_default();
                    left.extend(names.into_iter().map(|name| path.join(name)));
                }
                Ok(meta) if meta.is_file() => total += meta.len(),
                _ => {}
            }
        }
        lock(&self.progress).total = total;
        Ok(())
    }
}

/// A size and a time, which is what tells two files of one name apart.
fn described(path: &Path) -> String {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return "?".into();
    };
    let what = if meta.is_dir() {
        "a folder".into()
    } else {
        folder::size(meta.len())
    };
    let at = meta.modified().map(folder::when).unwrap_or_default();
    format!("{what}  ·  {at}")
}

/// Removes these, the last made first. Never more than them: a folder with
/// something else in it stays.
fn unmake<'a>(paths: impl DoubleEndedIterator<Item = &'a PathBuf>) {
    for path in paths.rev() {
        let is_dir = fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
        // What is left is seen, by whoever asks whether it is.
        let _ = if is_dir {
            fs::remove_dir(path)
        } else {
            fs::remove_file(path)
        };
    }
}

fn list(dir: &Path) -> io::Result<BTreeSet<std::ffi::OsString>> {
    fs::read_dir(dir)?
        .map(|entry| entry.map(|e| e.file_name()))
        .collect()
}

/// Gives `to` the permissions and the time of what it is a copy of.
fn keep_like(meta: &Metadata, to: &Path) -> io::Result<()> {
    if let Ok(at) = meta.modified()
        && let Ok(file) = File::open(to)
    {
        // A disk that cannot keep times is no reason to have no copy.
        let _ = file.set_modified(at);
    }
    let kept = meta.permissions();
    #[cfg(unix)]
    let kept = {
        use std::os::unix::fs::PermissionsExt as _;
        // Not to run as its owner, who may be another one now.
        fs::Permissions::from_mode(kept.mode() & 0o777)
    };
    match fs::set_permissions(to, kept) {
        // Nor is one that has no permissions, as a camera's card.
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Ok(()),
        kept => kept,
    }
}

/// A new file, which nobody else can read until it has the permissions of what
/// it is a copy of.
fn create(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(unix)]
fn link(to: &Path, at: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(to, at)
}

#[cfg(not(unix))]
fn link(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::other("links cannot be copied here"))
}

/// Renames, and never over something else: `std::fs::rename` does that without
/// a word.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    // `a` to `A` on a disk that calls them the same is no collision.
    let recased = from != to
        && from.parent() == to.parent()
        && from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase()
        && same(from, to);
    if recased {
        return fs::rename(from, to);
    }
    #[cfg(unix)]
    {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        use rustix::io::Errno;
        match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
            // A kind of disk that cannot promise it.
            Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => {}
            done => return done.map_err(Into::into),
        }
    }
    // Looked at first, which leaves only the moment between the two.
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

/// Whether two paths are one thing, by any road but a link at the end of it.
fn same(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let id = |path| fs::symlink_metadata(path).map(|m| (m.dev(), m.ino()));
        let (Ok(a_id), Ok(b_id)) = (id(a), id(b)) else {
            return false;
        };
        if a_id != b_id {
            return false;
        }
    }
    // Two hard links to one file are two names, and not the same.
    let (real_a, real_b) = (real(a), real(b));
    real_a.is_some()
        && (real_a == real_b
            || real_a.map(|p| p.to_string_lossy().to_lowercase())
                == real_b.map(|p| p.to_string_lossy().to_lowercase()))
}

/// The path with every link on the way followed, but not one at the end.
fn real(path: &Path) -> Option<PathBuf> {
    Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?))
}

/// Whether `inner` is `outer`, or somewhere in it.
fn within(inner: &Path, outer: &Path) -> bool {
    // A link to a folder has nothing in it of its own.
    if !fs::symlink_metadata(outer).is_ok_and(|m| m.is_dir()) {
        return false;
    }
    match (inner.canonicalize(), outer.canonicalize()) {
        (Ok(inner), Ok(outer)) => inner.starts_with(outer),
        _ => false,
    }
}

fn same_disk(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let disk = |path| fs::symlink_metadata(path).map(|m| m.dev()).ok();
        disk(a) == disk(b)
    }
    #[cfg(not(unix))]
    {
        a.components().next() == b.components().next()
    }
}

/// `path`, or the first name like it that is not taken: `note 2.txt`.
pub fn free(path: &Path) -> PathBuf {
    let is_dir = fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
    let stem = if is_dir { None } else { path.file_stem() };
    let stem = stem.or(path.file_name()).unwrap_or_default();
    let ending = if is_dir { None } else { path.extension() };
    let mut tried = path.to_path_buf();
    let mut n = 2;
    while fs::symlink_metadata(&tried).is_ok() {
        let mut name = stem.to_owned();
        name.push(format!(" {n}"));
        if let Some(ending) = ending {
            name.push(".");
            name.push(ending);
        }
        tried.set_file_name(name);
        n += 1;
    }
    tried
}

#[cfg(test)]
mod tests;
