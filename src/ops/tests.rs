use super::*;
use crate::tab::tests::Scratch;

/// Does it to the end, answering every question the same.
fn run(work: Work, answer: Answer) -> Report {
    let job = Job::start(work);
    loop {
        match job.news.recv_timeout(Duration::from_secs(20)).unwrap() {
            News::Asks(question) => question.answer.send((answer, false)).unwrap(),
            News::Done(report) => return report,
        }
    }
}

fn text(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| format!("<{:?}>", e.kind()))
}

/// Everything under a folder, with what is in the files.
fn tree(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for name in list(dir).unwrap() {
        let (path, name) = (dir.join(&name), name.to_string_lossy().into_owned());
        let kind = fs::symlink_metadata(&path).unwrap().file_type();
        if kind.is_symlink() {
            found.push(format!(
                "{name} -> {}",
                fs::read_link(&path).unwrap().display()
            ));
        } else if kind.is_dir() {
            found.push(format!("{name}/"));
            found.extend(
                tree(&path)
                    .into_iter()
                    .map(|inner| format!("{name}/{inner}")),
            );
        } else {
            found.push(format!("{name}={}", text(&path)));
        }
    }
    found
}

/// `Scratch`, with two folders `a` and `b` that have some names in common.
fn two(name: &str) -> (Scratch, PathBuf, PathBuf) {
    let scratch = Scratch::new(name);
    let (a, b) = (scratch.0.join("a"), scratch.0.join("b"));
    for (path, text) in [
        ("a/box/same", "from a"),
        ("a/box/only-a", "from a"),
        ("a/file.txt", "from a"),
        ("b/box/same", "from b"),
        ("b/box/only-b", "from b"),
        ("b/file.txt", "from b"),
    ] {
        let path = scratch.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    (scratch, a, b)
}

fn both(dir: &Path) -> Vec<PathBuf> {
    vec![dir.join("box"), dir.join("file.txt")]
}

const SKIPPED: [&str; 4] = [
    "box/",
    "box/only-b=from b",
    "box/same=from b",
    "file.txt=from b",
];

#[test]
fn every_answer_loses_nothing_and_undo_puts_it_all_back() {
    for take in [false, true] {
        for answer in [
            Answer::Skip,
            Answer::KeepBoth,
            Answer::Replace,
            Answer::Stop,
        ] {
            let (_scratch, a, b) = two(&format!("answers-{take}-{answer:?}"));
            let before = (tree(&a), tree(&b));
            let (from, to) = (both(&a), b.clone());
            let work = if take {
                Work::Move { from, to }
            } else {
                Work::Copy { from, to }
            };
            let report = run(work, answer);
            assert_eq!(report.problem, None, "{take} {answer:?}");
            assert_eq!(report.stopped, answer == Answer::Stop);
            let after = tree(&b);
            match answer {
                Answer::Skip | Answer::Stop => assert_eq!(after, SKIPPED),
                Answer::KeepBoth => {
                    assert_eq!(text(b.join("file 2.txt")), "from a");
                    assert_eq!(text(b.join("box 2/same")), "from a");
                    assert_eq!(text(b.join("file.txt")), "from b");
                }
                Answer::Replace => assert_eq!(
                    after,
                    [
                        "box/",
                        "box/only-a=from a",
                        "box/only-b=from b",
                        "box/same=from a",
                        "file.txt=from a"
                    ]
                ),
            }
            if !take {
                assert_eq!(tree(&a), before.0, "a copy leaves the original");
            } else if matches!(answer, Answer::KeepBoth | Answer::Replace) {
                assert_eq!(tree(&a), [""; 0]);
            }

            let undone = run(Work::Undo(report.steps), Answer::Stop);
            assert_eq!(undone.problem, None, "{take} {answer:?}");
            assert_eq!((tree(&a), tree(&b)), before, "{take} {answer:?}");
        }
    }
}

#[test]
fn a_copy_beside_itself_gets_a_name_and_a_move_there_does_nothing() {
    let (_scratch, a, _) = two("beside");
    let before = tree(&a);
    let there = |from| Work::Copy {
        from,
        to: a.clone(),
    };
    let report = run(there(vec![a.join("file.txt")]), Answer::Stop);
    assert_eq!(report.made, [a.join("file 2.txt")]);
    fs::remove_file(a.join("file 2.txt")).unwrap();
    let report = run(
        Work::Move {
            from: both(&a),
            to: a.clone(),
        },
        Answer::Stop,
    );
    assert!(report.steps.is_empty());
    assert_eq!(tree(&a), before);
}

#[test]
fn a_folder_does_not_go_inside_itself() {
    let (_scratch, a, _) = two("inside");
    let before = tree(&a);
    for take in [true, false] {
        let (from, to) = (vec![a.clone()], a.join("box"));
        let work = if take {
            Work::Move { from, to }
        } else {
            Work::Copy { from, to }
        };
        assert_eq!(run(work, Answer::Replace).problems, 1);
        assert_eq!(tree(&a), before);
    }
}

#[test]
fn what_holds_the_original_is_not_replaced_by_it() {
    let scratch = Scratch::new("holds");
    fs::create_dir_all(scratch.0.join("x")).unwrap();
    fs::write(scratch.0.join("x/x"), "inner").unwrap();
    let work = Work::Move {
        from: vec![scratch.0.join("x/x")],
        to: scratch.0.clone(),
    };
    assert_eq!(run(work, Answer::Replace).problems, 1);
    assert_eq!(text(scratch.0.join("x/x")), "inner");
}

#[test]
fn renaming_never_writes_over_and_can_change_only_the_case() {
    let scratch = Scratch::new("rename");
    let at = |name: &str| scratch.0.join(name);
    fs::write(at("other"), "other").unwrap();
    let work = |from: &str, to: &str| Work::Rename(vec![(at(from), at(to))]);
    assert_eq!(run(work("note.txt", "other"), Answer::Replace).problems, 1);
    assert_eq!(
        (text(at("note.txt")), text(at("other"))),
        ("hello".into(), "other".into())
    );
    assert_eq!(
        run(work("note.txt", "Note.txt"), Answer::Stop).problem,
        None
    );
    assert!(
        list(&scratch.0)
            .unwrap()
            .contains(std::ffi::OsStr::new("Note.txt"))
    );
    // An empty folder is what plain rename replaces without a word.
    assert_eq!(run(work("one", "two"), Answer::Replace).problems, 1);
}

#[test]
fn a_stopped_copy_leaves_no_half_of_a_file() {
    let scratch = Scratch::new("stopped");
    let big = scratch.0.join("big");
    File::create(&big).unwrap().set_len(20 << 30).unwrap();
    let to = scratch.0.join("two");
    let job = Job::start(Work::Copy {
        from: vec![big.clone()],
        to: to.clone(),
    });
    while job.progress().done == 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(to.join("big").exists());
    assert_eq!(job.progress().total, 20 << 30);
    drop(job);
    assert_eq!(tree(&to), [""; 0]);
    assert!(big.exists());
}

#[cfg(unix)]
#[test]
fn deleting_a_link_leaves_what_it_points_at() {
    let (_scratch, a, b) = two("delete");
    link(&b, &a.join("link")).unwrap();
    let before = tree(&b);
    let report = run(Work::Delete(vec![a.clone()]), Answer::Stop);
    assert!(report.problem.is_none() && report.steps.is_empty());
    assert!(!a.exists());
    assert_eq!(tree(&b), before);
}

#[cfg(unix)]
#[test]
fn a_copy_has_the_links_modes_and_times_and_says_what_it_left_out() {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let (scratch, a, _) = two("likeness");
    let to = scratch.0.join("two");
    link(Path::new("nowhere"), &a.join("broken")).unwrap();
    link(Path::new(".."), &a.join("round")).unwrap();
    let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let file = a.join("file.txt");
    File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(old)
        .unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o4751)).unwrap();
    fs::set_permissions(a.join("box"), fs::Permissions::from_mode(0o555)).unwrap();
    // Opened, a socket or a pipe would never answer.
    let _socket = std::os::unix::net::UnixListener::bind(a.join("s"));
    let has_socket = a.join("s").exists();

    let report = run(
        Work::Copy {
            from: vec![a.clone()],
            to: to.clone(),
        },
        Answer::Stop,
    );
    let copy = to.join("a");
    let mode = |path: PathBuf| fs::metadata(path).unwrap().mode() & 0o7777;
    assert_eq!(mode(copy.join("file.txt")), 0o751);
    assert_eq!(mode(copy.join("box")), 0o555);
    for dir in [&a, &copy] {
        fs::set_permissions(dir.join("box"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(
        fs::metadata(copy.join("file.txt"))
            .unwrap()
            .modified()
            .unwrap(),
        old
    );
    assert_eq!(
        report.problems,
        usize::from(has_socket),
        "{:?}",
        report.problem
    );
    let _ = fs::remove_file(a.join("s"));
    assert_eq!(tree(&copy), tree(&a));
}

/// On Linux `/dev/shm` is another disk than the rest, nearly always.
#[cfg(target_os = "linux")]
#[test]
fn moving_to_another_disk_takes_away_only_what_arrived() {
    let (scratch, a, _) = two("disks");
    let shm = PathBuf::from(format!("/dev/shm/skuff-{}", std::process::id()));
    if fs::create_dir_all(&shm).is_err() || same_disk(&shm, &a) {
        eprintln!("skipped: there is no other disk");
        return;
    }
    let _gone = Scratch(shm.clone());
    let before = tree(&a);
    let there = || Work::Move {
        from: vec![a.clone()],
        to: shm.clone(),
    };
    let report = run(there(), Answer::Stop);
    assert_eq!(report.problem, None);
    assert!(!a.exists());
    assert_eq!(tree(&shm.join("a")), before);
    assert_eq!(run(Work::Undo(report.steps), Answer::Stop).problem, None);
    assert_eq!(tree(&a), before);
    assert_eq!(tree(&shm), [""; 0]);

    // One part cannot be copied, so all of it stays and none of it is there.
    let _socket = std::os::unix::net::UnixListener::bind(a.join("s")).unwrap();
    let report = run(there(), Answer::Stop);
    assert_eq!((report.problems, report.steps.len()), (1, 0));
    assert_eq!(tree(&shm), [""; 0]);
    fs::remove_file(a.join("s")).unwrap();
    assert_eq!(tree(&a), before);

    // And what is thrown away there stays on that disk, and comes back.
    fs::write(shm.join("x y"), "there").unwrap();
    let report = run(Work::Trash(vec![shm.join("x y")]), Answer::Stop);
    assert_eq!(report.problem, None);
    let [Step::Trashed(at)] = &report.steps[..] else {
        panic!("{:?}", report.steps);
    };
    assert!(at.at.starts_with("/dev/shm"), "{at:?}");
    assert!(
        text(at.info.as_ref().unwrap())
            .contains(&format!("\nPath=skuff-{}/x%20y\n", std::process::id()))
    );
    // Where it is found when the trash is looked in.
    let (all, silent) = trash::list().unwrap();
    assert_eq!(silent, 0);
    let found = all.iter().find(|entry| Path::new(&entry.name) == at.at);
    assert_eq!(found.unwrap().was, Some(shm.join("x y")));
    let info = at.info.clone().unwrap();
    assert_eq!(run(Work::Undo(report.steps), Answer::Stop).problem, None);
    assert_eq!(text(shm.join("x y")), "there");
    assert!(!info.exists());
    drop(scratch);
}

#[test]
fn what_is_copied_out_of_an_archive_is_all_there_and_led_nowhere() {
    let scratch = Scratch::new("take-out");
    let (archive, to) = (scratch.0.join("a.tar"), scratch.0.join("to"));
    fs::write(&archive, archive::tests::tar()).unwrap();
    #[cfg(target_os = "macos")]
    let (mark, none) = ("com.apple.quarantine", rustix::fs::XattrFlags::empty());
    #[cfg(target_os = "macos")]
    rustix::fs::setxattr(&archive, mark, b"0081;;Test;", none).unwrap();
    fs::create_dir(&to).unwrap();
    fs::write(to.join("top.txt"), "mine").unwrap();
    let from = || -> Vec<PathBuf> {
        let names = ["top.txt", "docs", "trap", "gone"];
        names.iter().map(|name| archive.join(name)).collect()
    };
    let copy = |from| Work::Copy {
        from,
        to: to.clone(),
    };
    let report = run(copy(from()), Answer::KeepBoth);
    // On Windows no link is made, and that is said.
    let links = cfg!(unix);
    assert_eq!(report.problems, 2 - usize::from(links));
    assert!(report.problem.unwrap().starts_with("gone: "));
    let mut out = vec![
        "docs/",
        "docs/a.txt=from the archive",
        "docs/again.txt=from the archive",
        "docs/link -> /etc/passwd",
        "top 2.txt=new",
        "top.txt=mine",
        "trap/",
        "trap/inside=trapped",
    ];
    out.retain(|line| links || !line.contains(" -> "));
    assert_eq!(tree(&to), out);
    #[cfg(target_os = "macos")]
    for path in ["docs", "docs/a.txt", "docs/again.txt", "top 2.txt"] {
        // From the internet, and so is what was in it; and a copy of that.
        let (at, copy) = (to.join(path), scratch.0.join("copy"));
        assert!(
            rustix::fs::getxattr(&at, mark, &mut [0; 99][..]).is_ok(),
            "{path}"
        );
        fs::create_dir(&copy).unwrap();
        run(
            Work::Copy {
                from: vec![at],
                to: copy.clone(),
            },
            Answer::Stop,
        );
        let at = copy.join(Path::new(path).file_name().unwrap());
        assert!(
            rustix::fs::getxattr(&at, mark, &mut [0; 99][..]).is_ok(),
            "{path}"
        );
        fs::remove_dir_all(&copy).unwrap();
    }
    let meta = fs::metadata(to.join("docs/a.txt")).unwrap();
    let day = Duration::from_secs(1_000_000_000);
    assert_eq!(meta.modified().unwrap(), std::time::UNIX_EPOCH + day);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &str| fs::metadata(to.join(path)).unwrap().permissions().mode();
        assert_eq!(mode("docs/a.txt") & 0o7777, 0o750, "and not as its owner");
        assert_eq!(mode("docs") & 0o700, 0o700);
    }
    // Once more, into what is there; and only what is new is to be taken back.
    fs::remove_file(to.join("docs/a.txt")).unwrap();
    fs::write(to.join("docs/mine"), "mine").unwrap();
    let report = run(copy(vec![archive.join("docs")]), Answer::Replace);
    assert_eq!(report.problems, usize::from(!links), "{:?}", report.problem);
    assert_eq!(text(to.join("docs/a.txt")), "from the archive");
    assert_eq!(text(to.join("docs/mine")), "mine");
    let made = |step: &Step| matches!(step, Step::Made(path) if path.ends_with("docs/a.txt"));
    assert!(report.steps.iter().any(made), "{:?}", report.steps);
    let moved = |step: &Step| matches!(step, Step::Moved { .. });
    assert!(!report.steps.iter().any(moved), "{:?}", report.steps);
    // Nowhere but on the disk.
    let report = run(
        Work::Copy {
            from: vec![archive.join("docs")],
            to: archive.join("trap"),
        },
        Answer::Stop,
    );
    assert_eq!((report.problems, report.made.len()), (1, 0));
    assert_eq!(fs::read(&archive).unwrap(), archive::tests::tar());
}

#[test]
fn names_can_go_round_and_are_all_given_or_given_back() {
    let scratch = Scratch::new("rename-all");
    let dir = scratch.0.join("one");
    let here = || tree(&dir);
    let files: Vec<String> = (1..=4).map(|n| format!("{n}=file {n}")).collect();
    for n in 1..=4 {
        fs::write(dir.join(n.to_string()), format!("file {n}")).unwrap();
    }
    fs::remove_dir_all(dir.join("deep")).unwrap();
    assert_eq!(here(), files);
    let all = |names: &[(&str, &str)]| {
        let path = |(from, to): &(&str, &str)| (dir.join(from), dir.join(to));
        Work::Rename(names.iter().map(path).collect())
    };
    // Each to the next, and the last to the first.
    let round = [("1", "2"), ("2", "3"), ("3", "4"), ("4", "1")];
    let report = run(all(&round), Answer::Stop);
    assert_eq!((report.problems, report.made.len()), (0, 4));
    assert_eq!(here(), ["1=file 4", "2=file 1", "3=file 2", "4=file 3"]);
    assert_eq!(run(Work::Undo(report.steps), Answer::Stop).problems, 0);
    assert_eq!(here(), files);
    // One that is taken after all, and none is changed; nor by one that is
    // longer than a name can be, when the others have theirs.
    fs::write(dir.join("new"), "theirs").unwrap();
    let before = here();
    for bad in ["new", &"x".repeat(300)] {
        let report = run(all(&[("1", "2"), ("3", "5"), ("2", bad)]), Answer::Stop);
        assert_eq!((report.problems, report.steps.len()), (1, 0));
        let said = report.problem.unwrap();
        assert!(said.ends_with("no name was changed"), "{said}");
        assert_eq!(here(), before);
    }
}

#[cfg(unix)]
#[test]
fn what_is_put_back_is_where_it_was_and_writes_over_nothing() {
    use crate::trash::shown::tests::{as_listed, thrown_away};

    let scratch = Scratch::new("put-back");
    let notes = scratch.0.join(format!(
        ".Trash-{}/info",
        rustix::process::getuid().as_raw()
    ));
    let at = thrown_away(&scratch.0, "a", "gone/a");
    let report = run(Work::PutBack(as_listed(&at)), Answer::Stop);
    assert_eq!(report.problem, None);
    assert_eq!(text(scratch.0.join("gone/a")), "a");
    assert_eq!(tree(&notes), [""; 0]);
    // Taken back, it is in the trash again and not at its old name there.
    assert_eq!(run(Work::Undo(report.steps), Answer::Stop).problem, None);
    assert!(!scratch.0.join("gone/a").exists());

    // A name that is taken since.
    let at = thrown_away(&scratch.0, "b", "note.txt");
    let report = run(Work::PutBack(as_listed(&at)), Answer::Skip);
    assert_eq!((report.problem, at.exists()), (None, true));
    assert_eq!(tree(&notes).len(), 1);
    run(Work::PutBack(as_listed(&at)), Answer::KeepBoth);
    assert_eq!(text(scratch.0.join("note.txt")), "hello");
    assert_eq!(text(scratch.0.join("note 2.txt")), "b");
    assert_eq!(tree(&notes), [""; 0]);

    // And what is deleted from there leaves no note.
    let at = thrown_away(&scratch.0, "c", "c");
    let then = as_listed(&at);
    // Unless it is another of that name by now.
    let at = thrown_away(&scratch.0, "c", "another/c");
    let report = run(Work::Discard(then), Answer::Stop);
    assert_eq!((report.problems, at.exists()), (1, true));
    assert_eq!(
        run(Work::Discard(as_listed(&at)), Answer::Stop).problem,
        None
    );
    assert!(!at.exists());
    assert_eq!(tree(&notes), [""; 0]);
}

#[cfg(unix)]
#[test]
fn what_nobody_may_write_in_is_deleted_from_the_trash_and_what_it_links_to_is_not() {
    use crate::trash::shown::tests::{as_listed, thrown_away};
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let scratch = Scratch::new("locked");
    let (out, at) = (scratch.0.join("out"), thrown_away(&scratch.0, "mod", "mod"));
    let mode = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    fs::create_dir(&out).unwrap();
    fs::write(out.join("mine"), "mine").unwrap();
    fs::remove_file(&at).unwrap();
    fs::create_dir_all(at.join("box")).unwrap();
    fs::write(at.join("box/a"), "").unwrap();
    symlink(&out, at.join("box/link")).unwrap();
    for dir in [&at.join("box"), &at, &out] {
        mode(dir, 0o555);
    }
    let report = run(Work::Discard(as_listed(&at)), Answer::Stop);
    assert_eq!((report.problem, at.exists()), (None, false));
    assert_eq!(text(out.join("mine")), "mine");
    assert_eq!(
        fs::metadata(&out).unwrap().permissions().mode() & 0o777,
        0o555
    );
    mode(&out, 0o755);
}

#[cfg(unix)]
#[test]
fn a_copy_out_of_the_trash_has_the_name_it_had() {
    let scratch = Scratch::new("copy-out");
    let at = crate::trash::shown::tests::thrown_away(&scratch.0, "b.txt.2", "one/b.txt");
    let (from, to) = (vec![at], scratch.0.join("two"));
    run(
        Work::Copy {
            from,
            to: to.clone(),
        },
        Answer::Stop,
    );
    assert_eq!(text(to.join("b.txt")), "b.txt.2");
}
