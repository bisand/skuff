//! Drives that are plugged in: which there are, opening one, and letting go of
//! it so that it can be taken out. udisks2 does all of it, as it does for other
//! file browsers on Linux; elsewhere the system opens them by itself.

use std::path::PathBuf;
use std::sync::mpsc::Sender;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    /// What udisks2 knows it by.
    pub id: String,
    pub name: String,
    /// Where it is open, if it is.
    pub dir: Option<PathBuf>,
    /// Whether it takes a passphrase to open.
    pub locked: bool,
}

/// What can be done to the drive with this id.
#[cfg_attr(
    not(target_os = "linux"),
    expect(dead_code, reason = "done on Linux only")
)]
pub enum Task {
    Open(String, Option<String>),
    Eject(String),
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum Done {
    /// The drive with this id is open, here.
    Opened(String, PathBuf),
    /// It can be taken out.
    Out,
    Failed(String),
}

/// Does `task`, and tells how it went.
pub fn start(task: Task, tell: Sender<Done>) {
    std::thread::spawn(move || {
        let done = system::run(task).unwrap_or_else(Done::Failed);
        if tell.send(done).is_ok()
            && let Some(wake) = crate::tab::WAKE.get()
        {
            wake();
        }
    });
}

pub use system::watch;

#[cfg(not(target_os = "linux"))]
mod system {
    use std::sync::mpsc::{Receiver, channel};

    use super::{Done, Drive, Task};

    pub fn watch() -> Receiver<Vec<Drive>> {
        channel().1
    }

    pub fn run(_: Task) -> Result<Done, String> {
        Err("the system opens drives by itself here".into())
    }
}

#[cfg(target_os = "linux")]
mod system {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::Duration;

    use alpymist_dbus::{Connection, Error, Rule, Value};

    use super::{Done, Drive, Task};
    use crate::folder;

    const UDISKS: &str = "org.freedesktop.UDisks2";
    const BLOCK: &str = "org.freedesktop.UDisks2.Block";
    const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
    const ENCRYPTED: &str = "org.freedesktop.UDisks2.Encrypted";
    const DRIVE: &str = "org.freedesktop.UDisks2.Drive";

    /// The drives there are, now and every time that changes. Nothing is ever
    /// said where there is no udisks2.
    pub fn watch() -> Receiver<Vec<Drive>> {
        let (tell, drives) = channel();
        std::thread::spawn(move || listen(&tell));
        drives
    }

    fn listen(tell: &Sender<Vec<Drive>>) -> Option<()> {
        let bus = Connection::system().ok()?;
        let changes = bus.signals(Rule::from(UDISKS)).ok()?;
        let mut before = Vec::new();
        loop {
            let now = objects(&bus).map_or(Vec::new(), |all| found(&all));
            if now != before {
                before.clone_from(&now);
                tell.send(now).ok()?;
                if let Some(wake) = crate::tab::WAKE.get() {
                    wake();
                }
            }
            changes.recv().ok()?;
            // One stick is a good many signals.
            std::thread::sleep(Duration::from_millis(200));
            while changes.try_recv().is_ok() {}
        }
    }

    fn objects(bus: &Connection) -> Result<Value, Error> {
        bus.proxy(
            UDISKS,
            "/org/freedesktop/UDisks2",
            "org.freedesktop.DBus.ObjectManager",
        )
        .ask("GetManagedObjects", Vec::new())
    }

    fn object<'a>(all: &'a Value, path: &str) -> Option<&'a Value> {
        let mut all = all.entries();
        all.find_map(|(at, has)| (at.as_path() == Some(path)).then_some(has))
    }

    /// Another object that one names; `/` is none.
    fn named<'a>(has: &'a Value, interface: &str, property: &str) -> Option<&'a str> {
        let path = has.get(interface)?.get(property)?.as_path()?;
        (path != "/").then_some(path)
    }

    /// The locked one that `has` was unlocked from, or `has` itself: only that
    /// one knows what it is plugged in to.
    fn whole<'a>(all: &'a Value, has: &'a Value) -> &'a Value {
        let locked = named(has, BLOCK, "CryptoBackingDevice");
        locked.and_then(|path| object(all, path)).unwrap_or(has)
    }

    /// Those that can be plugged in. The machine's own disks are not among them:
    /// opening one takes an administrator's password.
    fn found(all: &Value) -> Vec<Drive> {
        let mut drives: Vec<Drive> = all
            .entries()
            .filter_map(|(path, has)| {
                let block = has.get(BLOCK)?;
                let outer = whole(all, has).get(BLOCK)?;
                let is = |name| outer.get(name).and_then(Value::as_bool) == Some(true);
                let locked = has.get(FILESYSTEM).is_none();
                if is("HintSystem")
                    || is("HintIgnore")
                    || locked && has.get(ENCRYPTED).is_none()
                    // Unlocked, what is in it is there by itself.
                    || named(has, ENCRYPTED, "CleartextDevice").is_some()
                {
                    return None;
                }
                let text = |from: &Value, name| {
                    let text = from.get(name).and_then(Value::as_str);
                    text.filter(|text| !text.is_empty()).map(str::to_owned)
                };
                let size = || {
                    let bytes = outer.get("Size").and_then(Value::as_i64).unwrap_or(0);
                    format!("{} drive", folder::size(bytes.unsigned_abs()))
                };
                let name = text(block, "IdLabel").or_else(|| text(outer, "HintName"));
                Some(Drive {
                    id: path.as_path()?.to_owned(),
                    name: folder::printable(&name.unwrap_or_else(size)),
                    dir: mounted(has),
                    locked,
                })
            })
            .collect();
        drives.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        drives
    }

    /// Where it is mounted first: its path as bytes, with a nought at the end.
    fn mounted(has: &Value) -> Option<PathBuf> {
        let first = has.get(FILESYSTEM)?.get("MountPoints")?.items().first()?;
        let bytes = first.items().iter().map_while(|byte| match byte {
            Value::U8(0) => None,
            Value::U8(byte) => Some(*byte),
            _ => None,
        });
        Some(OsString::from_vec(bytes.collect()).into())
    }

    fn options() -> Vec<Value> {
        vec![Value::named([])]
    }

    pub fn run(task: Task) -> Result<Done, String> {
        let bus = Connection::system().map_err(words)?;
        match task {
            Task::Open(id, passphrase) => open(&bus, id, passphrase),
            Task::Eject(id) => eject(&bus, &id),
        }
    }

    fn open(bus: &Connection, id: String, passphrase: Option<String>) -> Result<Done, String> {
        let inner = match passphrase {
            None => id.clone(),
            Some(passphrase) => {
                let mut body = vec![Value::from(passphrase)];
                body.append(&mut options());
                let inner = bus.proxy(UDISKS, &id, ENCRYPTED).ask("Unlock", body);
                let inner = inner.map_err(words)?;
                inner.as_path().ok_or("it did not unlock")?.to_owned()
            }
        };
        let mount = || {
            bus.proxy(UDISKS, &inner, FILESYSTEM)
                .ask("Mount", options())
        };
        let mut dir = mount();
        // What was just unlocked is looked at by the system first.
        for _ in 0..20 {
            match &dir {
                Err(e) if id != inner && unknown(e) => {}
                _ => break,
            }
            std::thread::sleep(Duration::from_millis(100));
            dir = mount();
        }
        let dir = match dir {
            Ok(dir) => dir.as_str().map(PathBuf::from),
            // By another program, since it was last looked at.
            Err(e) if e.name().is_some_and(|n| n.ends_with(".AlreadyMounted")) => {
                let all = objects(bus).map_err(words)?;
                object(&all, &inner).and_then(mounted)
            }
            Err(e) if id != inner && unknown(&e) => {
                return Err("it is unlocked, but nothing in it can be opened here".into());
            }
            Err(e) => return Err(words(e)),
        };
        let dir = dir.ok_or("it was not said where it was opened")?;
        Ok(Done::Opened(id, dir))
    }

    fn unknown(e: &Error) -> bool {
        e.name().is_some_and(|name| {
            name.ends_with(".UnknownMethod")
                || name.ends_with(".UnknownInterface")
                || name.ends_with(".UnknownObject")
        })
    }

    /// Everything on the drive is closed and locked, not only what was pointed
    /// at: it is the whole of it that is taken out.
    fn eject(bus: &Connection, id: &str) -> Result<Done, String> {
        let all = objects(bus).map_err(words)?;
        let gone = "it is not there any more";
        let drive =
            named(whole(&all, object(&all, id).ok_or(gone)?), BLOCK, "Drive").ok_or(gone)?;
        let on_it = |has| named(whole(&all, has), BLOCK, "Drive") == Some(drive);
        for (path, has) in all.entries().filter(|(_, has)| on_it(has)) {
            let filesystem = bus.proxy(UDISKS, path.as_path().unwrap_or("/"), FILESYSTEM);
            let times = has.get(FILESYSTEM).and_then(|f| f.get("MountPoints"));
            for _ in times.map_or(&[][..], Value::items) {
                filesystem.call("Unmount", options()).map_err(words)?;
            }
        }
        for (path, has) in all.entries().filter(|(_, has)| on_it(has)) {
            if named(has, ENCRYPTED, "CleartextDevice").is_some() {
                let locked = bus.proxy(UDISKS, path.as_path().unwrap_or("/"), ENCRYPTED);
                locked.call("Lock", options()).map_err(words)?;
            }
        }
        let can = |what: &str| {
            let drive = object(&all, drive).and_then(|has| has.get(DRIVE));
            drive.and_then(|d| d.get(what)).and_then(Value::as_bool) == Some(true)
        };
        // A stick or a card leaves its reader; a disk in a box is turned off.
        let last = if can("MediaRemovable") && can("Ejectable") {
            "Eject"
        } else if can("CanPowerOff") {
            "PowerOff"
        } else {
            return Ok(Done::Out);
        };
        let proxy = bus.proxy(UDISKS, drive, DRIVE);
        proxy.call(last, options()).map_err(words)?;
        Ok(Done::Out)
    }

    fn words(e: Error) -> String {
        let name = e.name().unwrap_or_default();
        if name.ends_with(".DeviceBusy") {
            "something still has a file open on it".into()
        } else if name.contains(".NotAuthorized") {
            "this account may not".into()
        } else {
            match e {
                Error::Method {
                    message: Some(message),
                    ..
                } if message.contains("Incorrect passphrase") => {
                    "that is not its passphrase".into()
                }
                Error::Method {
                    message: Some(message),
                    ..
                } => folder::printable(&message),
                e => e.to_string(),
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn block(path: &str, system: bool, more: Vec<(&str, Value)>) -> Value {
            let hint = [
                ("HintSystem", Value::Bool(system)),
                ("Size", Value::U64(16_000_000_000)),
            ];
            let mut has: Vec<(&str, Value)> = Vec::new();
            let mut block: Vec<(&str, Value)> = hint.into();
            for (name, value) in more {
                match name {
                    FILESYSTEM | ENCRYPTED => has.push((name, value)),
                    _ => block.push((name, value)),
                }
            }
            has.push((BLOCK, Value::named(block)));
            Value::Entry(Box::new(Value::path(path)), Box::new(Value::named(has)))
        }

        fn all(blocks: Vec<Value>) -> Value {
            Value::Array("{oa{sa{sv}}}".into(), blocks)
        }

        fn filesystem(at: &[&str]) -> (&'static str, Value) {
            let bytes = |path: &&str| {
                let bytes = path.bytes().chain([0]).map(Value::U8);
                Value::Array("y".into(), bytes.collect())
            };
            let at = Value::Array("ay".into(), at.iter().map(bytes).collect());
            (FILESYSTEM, Value::named([("MountPoints", at)]))
        }

        #[test]
        fn what_is_plugged_in_is_found_and_the_machine_s_own_is_not() {
            let inside = |path| {
                (
                    ENCRYPTED,
                    Value::named([("CleartextDevice", Value::path(path))]),
                )
            };
            let drives = found(&all(vec![
                block("/own", true, vec![filesystem(&["/boot"])]),
                block("/table", false, vec![]),
                block(
                    "/stick",
                    false,
                    vec![("IdLabel", "BILDER".into()), filesystem(&[])],
                ),
                block(
                    "/open",
                    false,
                    vec![filesystem(&["/run/media/ola/Mine bøker"])],
                ),
                block("/locked", false, vec![inside("/")]),
                block(
                    "/unlocked",
                    false,
                    vec![("IdLabel", "x".into()), inside("/inner")],
                ),
                // udisks2 calls what is unlocked the system's: what it is in says.
                block(
                    "/inner",
                    true,
                    vec![
                        ("CryptoBackingDevice", Value::path("/unlocked")),
                        ("IdLabel", "hemmelig".into()),
                        filesystem(&[]),
                    ],
                ),
                block(
                    "/own-inner",
                    false,
                    vec![
                        ("CryptoBackingDevice", Value::path("/own")),
                        filesystem(&[]),
                    ],
                ),
            ]));
            let drive = |id: &str, name: &str, dir: Option<&str>, locked| Drive {
                id: id.into(),
                name: name.into(),
                dir: dir.map(PathBuf::from),
                locked,
            };
            assert_eq!(
                drives,
                [
                    drive("/locked", "16 GB drive", None, true),
                    drive(
                        "/open",
                        "16 GB drive",
                        Some("/run/media/ola/Mine bøker"),
                        false
                    ),
                    drive("/stick", "BILDER", None, false),
                    drive("/inner", "hemmelig", None, false),
                ]
            );
        }
    }
}
