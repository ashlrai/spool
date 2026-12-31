//! The accessibility calls of macOS. Its libraries are opened when an agent uses
//! an app. Linked in, they would make every other command start slower.
use super::{Act, Desk, Look, Part, Read};
use anyhow::{Context, Result, bail, ensure};
use std::{
    cell::Cell,
    ffi::{CStr, CString, OsStr, c_void},
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::{null, null_mut},
    thread::sleep,
    time::{Duration, Instant},
};

const LIBRARIES: [&CStr; 2] = [
    c"/System/Library/Frameworks/ApplicationServices.framework/ApplicationServices",
    c"/System/Library/Frameworks/Security.framework/Security",
];
const PERMISSION: &str = "macOS does not let Spool use other apps yet. The operator allows it in \
    System Settings, Privacy & Security, Accessibility, by turning on the app that starts Spool. \
    macOS 27.2 calls that page Device Control and Data Access, and 27.3 System & App Protection \
    Override.";
const PICTURES: &str = "macOS does not let Spool take pictures yet. The operator allows it in \
    System Settings, Privacy & Security, Screen & System Audio Recording, by turning on the app \
    that starts Spool.";

/// What a build may be: signed by nobody, or with the certificate that Xcode
/// makes for trying out an app. What other people get is signed in another way.
const BUILD: &str = "!(anchor apple) and (!(certificate leaf[subject.CN] exists) or \
    anchor apple generic and certificate leaf[subject.CN] = \"Apple Development: \"*)";
/// macOS says this about a program without any signature.
const UNSIGNED: i32 = -67062;
/// Do not ask on the network whether a certificate still counts.
const OFFLINE: u32 = 1 << 29;

/// The most one look reads, in parts, levels and time.
const PARTS: usize = 4000;
const LEVELS: usize = 100;
const READING: Duration = Duration::from_secs(8);
/// How long an app may take to answer one call, in seconds.
const PATIENCE: f32 = 3.0;
/// The same for one that makes it act. A question that stops the app until
/// somebody answers it takes this long.
const ACTING: f32 = 1.0;

const UTF8: u32 = 0x0800_0100;
const INTEGER: isize = 3;
const DOUBLE: isize = 13;
const BUSY: i32 = -25204;
const DENIED: i32 = -25211;
const ALL_WINDOWS: u32 = 0;
const THIS_WINDOW: u32 = 1 << 3;
/// Asks what is unique about a process. Not in the libc crate.
const UNIQUE: i32 = 17;

type Ref = *const c_void;
/// Where a message to a part really goes, and for whom a process works. Both
/// are in no header.
type Asks = (
    unsafe extern "C" fn(Ref, *mut i32) -> i32,
    unsafe extern "C" fn(i32) -> i32,
);

#[repr(C)]
struct Range(isize, isize);

macro_rules! system {
    ($($name:ident($($arg:ident: $kind:ty),*) -> $back:ty;)*) => {
        /// Addresses of what this file calls.
        #[allow(non_snake_case)]
        struct System { $($name: unsafe extern "C" fn($($kind),*) -> $back,)* }

        impl System {
            fn load() -> Result<Self> {
                // SAFETY: libraries of macOS itself, never closed again. The
                // types are those of Apple's headers.
                unsafe {
                    for library in LIBRARIES {
                        ensure!(!libc::dlopen(library.as_ptr(), libc::RTLD_LAZY).is_null(), "this macOS has no {library:?}");
                    }
                    Ok(System { $($name: std::mem::transmute::<Ref, unsafe extern "C" fn($($kind),*) -> $back>(find(stringify!($name))?),)* })
                }
            }
        }
    };
}

system! {
    AXIsProcessTrusted() -> u8;
    AXUIElementCreateApplication(process: i32) -> Ref;
    AXUIElementCreateSystemWide() -> Ref;
    AXUIElementSetMessagingTimeout(element: Ref, seconds: f32) -> i32;
    AXUIElementCopyMultipleAttributeValues(element: Ref, names: Ref, options: u32, values: *mut Ref) -> i32;
    AXUIElementCopyAttributeValue(element: Ref, name: Ref, value: *mut Ref) -> i32;
    AXUIElementIsAttributeSettable(element: Ref, name: Ref, yes: *mut u8) -> i32;
    AXUIElementSetAttributeValue(element: Ref, name: Ref, value: Ref) -> i32;
    AXUIElementCopyActionNames(element: Ref, names: *mut Ref) -> i32;
    AXUIElementPerformAction(element: Ref, name: Ref) -> i32;
    AXUIElementGetPid(element: Ref, process: *mut i32) -> i32;
    _AXUIElementGetWindow(element: Ref, window: *mut u32) -> i32;
    AXUIElementGetTypeID() -> usize;
    CGPreflightScreenCaptureAccess() -> bool;
    CGEventSourceSecondsSinceLastEventType(source: i32, kind: u32) -> f64;
    CGWindowListCopyWindowInfo(options: u32, window: u32) -> Ref;
    SecRequirementCreateWithString(text: Ref, flags: u32, rule: *mut Ref) -> i32;
    SecCodeCopyGuestWithAttributes(host: Ref, about: Ref, flags: u32, code: *mut Ref) -> i32;
    SecCodeCheckValidity(code: Ref, flags: u32, rule: Ref) -> i32;
    CFGetTypeID(value: Ref) -> usize;
    CFHash(value: Ref) -> usize;
    CFRetain(value: Ref) -> Ref;
    CFRelease(value: Ref) -> ();
    CFArrayCreate(allocator: Ref, values: *const Ref, count: isize, callbacks: Ref) -> Ref;
    CFArrayGetTypeID() -> usize;
    CFArrayGetCount(array: Ref) -> isize;
    CFArrayGetValueAtIndex(array: Ref, at: isize) -> Ref;
    CFDictionaryCreate(allocator: Ref, keys: *const Ref, values: *const Ref, count: isize, of_keys: Ref, of_values: Ref) -> Ref;
    CFDictionaryGetValue(entries: Ref, key: Ref) -> Ref;
    CFStringCreateWithBytes(allocator: Ref, bytes: *const u8, count: isize, encoding: u32, external: u8) -> Ref;
    CFStringGetTypeID() -> usize;
    CFStringGetLength(text: Ref) -> isize;
    CFStringGetBytes(text: Ref, range: Range, encoding: u32, loss: u8, external: u8, buffer: *mut u8, size: isize, used: *mut isize) -> isize;
    CFNumberCreate(allocator: Ref, kind: isize, value: *const c_void) -> Ref;
    CFNumberGetTypeID() -> usize;
    CFNumberGetValue(number: Ref, kind: isize, value: *mut c_void) -> bool;
    CFBooleanGetTypeID() -> usize;
    CFBooleanGetValue(yes: Ref) -> bool;
}

fn find(name: &str) -> Result<Ref> {
    let name = CString::new(name)?;
    // SAFETY: only looks a name up.
    let at = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    ensure!(
        !at.is_null(),
        "this macOS has no {}",
        name.to_string_lossy()
    );
    Ok(at)
}

fn constant(name: &str) -> Result<Ref> {
    // SAFETY: a constant pointer inside a library that stays open.
    Ok(unsafe { *find(name)?.cast::<Ref>() })
}

const NAMES: [&str; 13] = [
    "AXRole",
    "AXSubrole",
    "AXIdentifier",
    "AXTitle",
    "AXDescription",
    "AXPlaceholderValue",
    "AXHelp",
    "AXEnabled",
    "AXSelected",
    "AXExpanded",
    "AXTitleUIElement",
    "AXChildren",
    "AXSelectedRows",
];

/// Whose a part of a window is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    App,
    /// A service of macOS shows it in the app, such as a file panel.
    Panel,
    Other,
}

pub struct Mac {
    system: System,
    asks: Option<Asks>,
    names: Ref,
    yes: Ref,
    /// The words for a question about a process, and what a build has to be.
    question: [Ref; 3],
    rule: Ref,
    app: Ref,
    process: i32,
    /// Which run of its program that is.
    run: Option<[u64; 2]>,
    program: PathBuf,
    /// Where an installed app is. A build has none.
    installed: Option<PathBuf>,
    /// The build that Spool has just started.
    fresh: Option<PathBuf>,
    /// The parts of the last look.
    parts: Vec<Ref>,
    end: Instant,
    cut: bool,
    /// The app left something unanswered during this look.
    busy: Cell<bool>,
}

// SAFETY of the calls below: every value comes from a "Create" or "Copy" call,
// or is retained here, and is released once. Types are checked before use.
impl Mac {
    pub fn new() -> Result<Self> {
        let mac = Mac::load()?;
        ensure!(
            unsafe { (mac.system.AXIsProcessTrusted)() } != 0,
            PERMISSION
        );
        Ok(mac)
    }

    fn load() -> Result<Self> {
        let system = System::load()?;
        let asks = find("_AXUIElementGetActualPid")
            .and_then(|real| Ok((real, find("responsibility_get_pid_responsible_for_pid")?)));
        let mut mac = Mac {
            // SAFETY: both have this type wherever they exist.
            asks: asks.ok().map(|a| unsafe { std::mem::transmute(a) }),
            yes: constant("kCFBooleanTrue")?,
            question: [
                constant("kSecGuestAttributePid")?,
                constant("kSecGuestAttributeDynamicCode")?,
                find("kCFTypeDictionaryKeyCallBacks")?,
            ],
            rule: null(),
            names: null(),
            app: null(),
            process: 0,
            run: None,
            program: PathBuf::new(),
            installed: None,
            fresh: None,
            parts: vec![],
            end: Instant::now(),
            cut: false,
            busy: Cell::new(false),
            system,
        };
        let (names, rule) = (NAMES.map(|n| mac.string(n)), mac.string(BUILD));
        let s = &mac.system;
        unsafe {
            let everything = (s.AXUIElementCreateSystemWide)();
            (s.AXUIElementSetMessagingTimeout)(everything, PATIENCE);
            (s.CFRelease)(everything);
            // Without callbacks the array does not own its strings. Both stay.
            mac.names = (s.CFArrayCreate)(null(), names.as_ptr(), names.len() as isize, null());
            let code = (s.SecRequirementCreateWithString)(rule, 0, &mut mac.rule);
            ensure!(
                code == 0,
                "this macOS can't tell who signed an app ({code})"
            );
        }
        mac.release(rule);
        Ok(mac)
    }

    fn string(&self, text: &str) -> Ref {
        let count = text.len() as isize;
        unsafe { (self.system.CFStringCreateWithBytes)(null(), text.as_ptr(), count, UTF8, 0) }
    }

    fn release(&self, value: Ref) {
        if !value.is_null() {
            unsafe { (self.system.CFRelease)(value) };
        }
    }

    fn items(&self, array: Ref) -> Vec<Ref> {
        let s = &self.system;
        unsafe {
            if array.is_null() || (s.CFGetTypeID)(array) != (s.CFArrayGetTypeID)() {
                return vec![];
            }
            let all = 0..(s.CFArrayGetCount)(array);
            all.map(|i| (s.CFArrayGetValueAtIndex)(array, i)).collect()
        }
    }

    /// Text as it is, numbers and yes or no as digits, nothing for the rest.
    fn text(&self, value: Ref) -> Option<String> {
        let s = &self.system;
        unsafe {
            let kind = (s.CFGetTypeID)(value);
            if kind == (s.CFStringGetTypeID)() {
                let count = (s.CFStringGetLength)(value);
                let mut bytes = vec![0; count as usize * 3];
                let (size, mut used) = (bytes.len() as isize, 0);
                let all = Range(0, count);
                (s.CFStringGetBytes)(
                    value,
                    all,
                    UTF8,
                    b'?',
                    0,
                    bytes.as_mut_ptr(),
                    size,
                    &mut used,
                );
                bytes.truncate(used as usize);
                Some(String::from_utf8_lossy(&bytes).into_owned())
            } else if kind == (s.CFBooleanGetTypeID)() {
                Some(u8::from((s.CFBooleanGetValue)(value)).to_string())
            } else if kind == (s.CFNumberGetTypeID)() {
                let mut number = 0f64;
                (s.CFNumberGetValue)(value, DOUBLE, (&raw mut number).cast());
                Some(((number * 1000.0).round() / 1000.0).to_string())
            } else {
                None
            }
        }
    }

    /// Whether a call worked. A part that is gone is left out, but one that
    /// does not answer could be anything.
    fn worked(&self, code: i32) -> bool {
        self.busy.set(self.busy.get() || code == BUSY);
        code == 0
    }

    /// One attribute. The caller releases it.
    fn copy(&self, element: Ref, name: &str) -> Result<Ref, i32> {
        if self.busy.get() {
            return Err(BUSY);
        }
        let (key, mut value) = (self.string(name), null());
        let code = unsafe { (self.system.AXUIElementCopyAttributeValue)(element, key, &mut value) };
        self.release(key);
        self.worked(code).then_some(value).ok_or(code)
    }

    fn word(&self, element: Ref, name: &str) -> Option<String> {
        let value = self.copy(element, name).ok()?;
        let word = self.text(value);
        self.release(value);
        word
    }

    fn is(&self, element: Ref, name: &str) -> bool {
        self.word(element, name).as_deref() == Some("1")
    }

    /// Whose a part is. The app that hands out a reference decides which process
    /// it names, so where a message goes counts too. Asks neither of them.
    fn owner(&self, element: Ref) -> Owner {
        let s = &self.system;
        let (mut named, mut real) = (0, 0);
        unsafe {
            if element.is_null() || (s.CFGetTypeID)(element) != (s.AXUIElementGetTypeID)() {
                return Owner::Other;
            }
            (s.AXUIElementGetPid)(element, &mut named);
            if let Some((actual, _)) = self.asks {
                actual(element, &mut real);
                return self.whose(named).max(self.whose(real));
            }
        }
        if named == self.process {
            Owner::App
        } else {
            Owner::Panel
        }
    }

    fn whose(&self, process: i32) -> Owner {
        if process == self.process {
            return Owner::App;
        }
        let works_for = |p: i32| self.asks.map(|(_, works_for)| unsafe { works_for(p) });
        // An installed app that was started in a terminal works for that, and so
        // do its helpers. A build could use this to get at other apps.
        let host = match self.installed {
            Some(_) => works_for(self.process),
            None => Some(self.process),
        };
        if works_for(process) != host {
            return Owner::Other;
        }
        helper(&path(process), self.installed.as_deref())
    }

    fn set(&self, element: Ref, name: &str, value: Ref) -> i32 {
        let key = self.string(name);
        let code = unsafe { (self.system.AXUIElementSetAttributeValue)(element, key, value) };
        self.release(key);
        code
    }

    /// The answer to all names, or None if one is missing.
    fn all(&self, values: Ref) -> Option<[Ref; NAMES.len()]> {
        self.items(values).try_into().ok()
    }

    /// Read one part and some levels of what is in it. None when it is gone,
    /// enough is read or the app is busy.
    fn part(&mut self, element: Ref, levels: usize, read: Read) -> Option<Part> {
        let enough = self.parts.len() >= PARTS || Instant::now() > self.end;
        self.cut |= enough;
        if enough || self.busy.get() {
            return None;
        }
        let owner = self.owner(element);
        if owner == Owner::Other {
            self.parts.push(null());
            return Some(Part {
                foreign: true,
                ..Part::default()
            });
        }
        let s = &self.system;
        let mut values = null();
        let code = unsafe {
            (s.AXUIElementCopyMultipleAttributeValues)(element, self.names, 0, &mut values)
        };
        if !self.worked(code) {
            return None;
        }
        let Some(found) = self.all(values) else {
            self.release(values);
            return None;
        };
        let text = |at: usize| self.text(found[at]).filter(|t| !t.is_empty());
        let mut part = Part {
            at: self.parts.len(),
            key: unsafe { (s.CFHash)(element) },
            role: text(0).unwrap_or_default().replacen("AX", "", 1),
            kind: text(1).unwrap_or_default().replacen("AX", "", 1),
            id: text(2).unwrap_or_default(),
            name: (3..7).find_map(text).unwrap_or_default(),
            disabled: text(7).as_deref() == Some("0"),
            selected: text(8).as_deref() == Some("1"),
            expanded: text(9).as_deref() == Some("1"),
            foreign: owner != Owner::App,
            ..Part::default()
        };
        // Its label is another part, such as the text in front of a field.
        let label = found[10];
        if part.name.is_empty()
            && self.owner(label) == Owner::App
            && self.word(label, "AXSubrole").as_deref() != Some("AXSecureTextField")
        {
            part.name = self.word(label, "AXValue").unwrap_or_default();
        }
        let array = unsafe { (s.CFGetTypeID)(found[12]) == (s.CFArrayGetTypeID)() };
        part.picked = array.then(|| self.items(found[12]).len());
        let mut actions = null();
        self.worked(unsafe { (s.AXUIElementCopyActionNames)(element, &mut actions) });
        let names = self.items(actions).into_iter().filter_map(|a| self.text(a));
        part.does = names
            .filter_map(|a| a.strip_prefix("AX").map(str::to_owned))
            .collect();
        self.release(actions);
        if part.role == "Window" {
            self.worked(unsafe { (s._AXUIElementGetWindow)(element, &mut part.window) });
        } else if part.role == "Row" {
            let (key, mut yes) = (self.string("AXSelected"), 0);
            self.worked(unsafe { (s.AXUIElementIsAttributeSettable)(element, key, &mut yes) });
            self.release(key);
            part.selectable = yes != 0;
        }
        // What a password field holds is not even asked for.
        if !part.secret() && !part.layout() {
            part.value = self.word(element, "AXValue");
        }
        self.parts.push(unsafe { (s.CFRetain)(element) });
        let mut kids = if part.secret() {
            vec![]
        } else {
            self.items(found[11])
        };
        // A sheet comes last, and so does an open menu of a list. Read it first,
        // so that it is known in any case.
        let (all, most) = (kids.len(), read.most(&part.role));
        let over = |k: &Ref| {
            self.owner(*k) == Owner::App
                && matches!(
                    self.word(*k, "AXRole").as_deref(),
                    Some("AXSheet" | "AXMenu")
                )
        };
        if (all > most || ["Window", "Sheet"].contains(&part.role.as_str()))
            && kids.last().is_some_and(over)
        {
            kids.rotate_right(1);
        }
        kids.truncate(most);
        part.more = all - kids.len();
        // Another process answers slowly, and only its Cancel button is of use.
        let levels = if part.foreign { levels.min(1) } else { levels };
        if levels > 0 {
            part.kids = kids
                .into_iter()
                .filter_map(|k| self.part(k, levels - 1, read))
                .collect();
        } else if !kids.is_empty() && !part.foreign && part.role != "MenuBarItem" {
            self.cut = true;
        }
        if self.cut {
            part.more = all - part.kids.len();
        }
        self.release(values);
        Some(part)
    }

    fn forget(&mut self) {
        for part in std::mem::take(&mut self.parts) {
            self.release(part);
        }
    }

    fn alive(&self) -> bool {
        self.run.is_some() && self.run == run_of(self.process)
    }

    /// Every process that runs this very file. Names and IDs can be made up. A
    /// hard link even gives the program of a person's app the path of a build,
    /// but it does not change where that was started.
    fn processes(&self) -> Vec<i32> {
        let mut all = vec![0; 16384];
        // SAFETY: fills a buffer of the given size.
        let count =
            unsafe { libc::proc_listallpids(all.as_mut_ptr().cast(), (all.len() * 4) as i32) };
        all.truncate(count.max(0) as usize);
        let here = |path: PathBuf| path == self.program;
        all.retain(|p| {
            here(path(*p)) && (self.installed.is_some() || origin(*p).is_some_and(here))
        });
        all.sort_unstable();
        all
    }

    /// Who signed what a process runs: 0 when it may be a build. This is about
    /// the running program, because an agent can swap the file at any time.
    fn signer(&self, process: i32) -> i32 {
        let s = &self.system;
        let [pid, running, calls] = self.question;
        let mut code = null();
        unsafe {
            let number = (s.CFNumberCreate)(null(), INTEGER, (&raw const process).cast());
            let (keys, values) = ([pid, running], [number, self.yes]);
            let about =
                (s.CFDictionaryCreate)(null(), keys.as_ptr(), values.as_ptr(), 2, calls, null());
            let mut said = (s.SecCodeCopyGuestWithAttributes)(null(), about, 0, &mut code);
            if said == 0 {
                said = (s.SecCodeCheckValidity)(code, OFFLINE, self.rule);
            }
            for value in [number, about, code] {
                self.release(value);
            }
            if said == UNSIGNED { 0 } else { said }
        }
    }

    /// See `attach`.
    fn turn_to(&mut self, app: &Path, built: bool) -> Result<bool> {
        self.program = program(app)?;
        self.installed = (!built).then(|| app.into());
        let all = self.processes().into_iter();
        // Taken before the check, so that no other program can come after it.
        let all: Vec<_> = all.filter_map(|p| Some((p, run_of(p)?))).collect();
        if built {
            ensure!(
                self.asks.is_some(),
                "This macOS does not tell which process a part of a window belongs to, so \
                 Spool can't use apps that agents build."
            );
            ensure!(
                fs::metadata(&self.program)?.nlink() == 1,
                "The program of this app is a hard link, so it could be somebody else's. Copy \
                 it into the app instead."
            );
            for (process, run) in &all {
                let code = self.signer(*process);
                if code != 0 && run_of(*process) == Some(*run) {
                    bail!(
                        "This is not a build that agents may use ({code}). It is signed for \
                         other people, or it was changed after it was signed. Leave it unsigned, \
                         sign it to run locally or use an Apple Development certificate."
                    );
                }
            }
        }
        let (process, run) = all.first().map_or((0, None), |(p, run)| (*p, Some(*run)));
        if run != self.run {
            self.forget();
            self.release(self.app);
            self.app = null();
            (self.process, self.run) = (process, run);
            if process != 0 {
                self.app = unsafe { (self.system.AXUIElementCreateApplication)(process) };
                // Electron builds its tree only when asked. Others ignore this.
                self.set(self.app, "AXManualAccessibility", self.yes);
            }
        }
        Ok(process != 0)
    }

    /// The process of each window that macOS shows for this question.
    fn owners(&self, which: u32, window: u32) -> Vec<i32> {
        let key = self.string("kCGWindowOwnerPID");
        let found = unsafe { (self.system.CGWindowListCopyWindowInfo)(which, window) };
        let owner = |entry: Ref| {
            let owner = unsafe { (self.system.CFDictionaryGetValue)(entry, key) };
            (!owner.is_null()).then(|| self.text(owner))??.parse().ok()
        };
        let owners = self.items(found).into_iter().filter_map(owner).collect();
        self.release(found);
        self.release(key);
        owners
    }
}

impl Drop for Mac {
    fn drop(&mut self) {
        self.forget();
        self.release(self.app);
    }
}

/// One entry of an app's own description.
fn info(app: &Path, key: &str) -> Result<String> {
    let mut command = Command::new("/usr/bin/plutil");
    command
        .args(["-extract", key, "raw", "-o", "-"])
        .arg(app.join("Contents/Info.plist"));
    let out = command.output()?;
    ensure!(out.status.success(), "this app does not say its {key}");
    Ok(String::from_utf8(out.stdout)?.trim().into())
}

/// The file an app runs. An agent writes the description of its own app, and
/// could name the program of somebody else's there.
pub fn program(app: &Path) -> Result<PathBuf> {
    let name = info(app, "CFBundleExecutable")?;
    let program = app.join("Contents/MacOS").join(name).canonicalize();
    let program = program.context("this app has no program")?;
    ensure!(
        program.starts_with(app),
        "this app runs a program from elsewhere"
    );
    Ok(program)
}

/// The file that a process runs, as macOS calls it now.
fn path(process: i32) -> PathBuf {
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: fills a buffer of the given size.
    let used = unsafe { libc::proc_pidpath(process, path.as_mut_ptr().cast(), path.len() as u32) };
    OsStr::from_bytes(&path[..used.max(0) as usize]).into()
}

/// What a program that works for an app is, going by where it is.
fn helper(program: &Path, installed: Option<&Path>) -> Owner {
    // What is below Volumes is not part of macOS, but for its web engine.
    let system = program.starts_with("/System") && !program.starts_with("/System/Volumes")
        || program.starts_with("/System/Volumes/Preboot/Cryptexes");
    let name = program.file_name().unwrap_or_default().to_string_lossy();
    let service = |part: &Path| part.extension().is_some_and(|e| e == "xpc" || e == "appex");
    if system && name.starts_with("com.apple.WebKit.WebContent")
        || installed.is_some_and(|app| program.starts_with(app))
    {
        Owner::App
    } else if system && program.ancestors().any(service) {
        Owner::Panel
    } else {
        Owner::Other
    }
}

/// The path that a process was started with. macOS writes accents in another way
/// there than the disk has them.
fn origin(process: i32) -> Option<PathBuf> {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, process];
    // A smaller buffer gets the end instead of the start.
    let mut words = vec![0u8; 1 << 20];
    let mut size = words.len();
    // SAFETY: fills a buffer of the given size.
    let code = unsafe {
        let buffer = words.as_mut_ptr().cast();
        libc::sysctl(name.as_mut_ptr(), 3, buffer, &mut size, null_mut(), 0)
    };
    // The number of arguments comes before it.
    let path = words.get(4..size)?.split(|b| *b == 0).next()?;
    let path = Path::new(OsStr::from_bytes(path));
    (code == 0 && path.is_absolute()).then(|| path.canonicalize().ok())?
}

/// What tells this run of a program from any other. The number of a process is
/// used again, and it stays when the process turns into another program.
fn run_of(process: i32) -> Option<[u64; 2]> {
    let mut all = [0u64; 7];
    let size = size_of_val(&all) as i32;
    // SAFETY: fills a buffer of the given size.
    let used = unsafe { libc::proc_pidinfo(process, UNIQUE, 0, all.as_mut_ptr().cast(), size) };
    (used == size).then_some([all[2], all[4]])
}

impl Desk for Mac {
    fn id(&self, app: &Path) -> Result<String> {
        info(app, "CFBundleIdentifier")
    }

    fn attach(&mut self, app: &Path, built: bool) -> Result<bool> {
        let found = self.turn_to(app, built);
        // What Spool has just started does not stay when it is refused.
        let settled = !matches!(found, Ok(false));
        if settled && self.fresh.take_if(|f| f == app).is_some() && found.is_err() {
            self.quit()?;
        }
        found
    }

    fn look(&mut self, read: Read) -> Result<Look> {
        self.forget();
        self.end = Instant::now() + READING;
        self.cut = false;
        self.busy.set(false);
        let mut look = Look::default();
        // An open menu can hang beside the windows instead of inside one.
        for (list, role) in [("AXWindows", "AXWindow"), ("AXChildren", "AXMenu")] {
            let top = match self.copy(self.app, list) {
                Ok(top) => top,
                Err(_) if !self.alive() => break,
                // Taken away while an agent works, or not given for this app.
                Err(DENIED) => bail!(PERMISSION),
                Err(_) => continue,
            };
            for element in self.items(top) {
                // What belongs to another app is not even asked what it is.
                let fits = match self.owner(element) {
                    Owner::Other => role == "AXWindow",
                    _ => self.word(element, "AXRole").as_deref() == Some(role),
                };
                if fits {
                    look.windows.extend(self.part(element, LEVELS, read));
                }
            }
            self.release(top);
        }
        if let Ok(bar) = self.copy(self.app, "AXMenuBar") {
            // The first menu belongs to macOS: log out, shut down, recent files.
            let levels = if read == Read::Menus { LEVELS } else { 1 };
            let menus = self.part(bar, levels, read);
            look.menus = menus.map_or(vec![], |b| b.kids.into_iter().skip(1).collect());
            self.release(bar);
        }
        look.front = self.is(self.app, "AXFrontmost");
        look.hidden = self.is(self.app, "AXHidden");
        look.cut = self.cut;
        // It can also have turned into another program.
        if !self.alive() {
            return Ok(Look {
                quit: true,
                ..Look::default()
            });
        }
        ensure!(!self.busy.get(), "The app does not answer right now.");
        Ok(look)
    }

    fn act(&mut self, at: usize, act: &Act) -> Result<()> {
        let element = *self.parts.get(at).context("look first")?;
        ensure!(
            self.alive() && self.owner(element) != Owner::Other,
            "This is not there any more."
        );
        unsafe { (self.system.AXUIElementSetMessagingTimeout)(element, ACTING) };
        let code = match act {
            Act::Do(name) => {
                let name = self.string(&format!("AX{name}"));
                let code = unsafe { (self.system.AXUIElementPerformAction)(element, name) };
                self.release(name);
                code
            }
            Act::Select => self.set(element, "AXSelected", self.yes),
            Act::Number(number) => {
                let number = (&raw const *number).cast();
                let number = unsafe { (self.system.CFNumberCreate)(null(), DOUBLE, number) };
                let code = self.set(element, "AXValue", number);
                self.release(number);
                code
            }
            Act::Text(text) => {
                // An app notices new text only in the field it takes text from.
                self.set(element, "AXFocused", self.yes);
                let end = Instant::now() + Duration::from_millis(500);
                while !self.is(element, "AXFocused") && Instant::now() < end {
                    sleep(Duration::from_millis(20));
                }
                let text = self.string(text);
                let code = self.set(element, "AXValue", text);
                self.release(text);
                code
            }
        };
        // Busy means the app is still at it. The next look tells what it did.
        ensure!(code == 0 || code == BUSY, "The app refused this ({code}).");
        Ok(())
    }

    fn idle(&self) -> f64 {
        unsafe { (self.system.CGEventSourceSecondsSinceLastEventType)(1, u32::MAX) }
    }

    fn start(&mut self, app: &Path, afresh: bool, shown: bool) -> Result<()> {
        // macOS starts it, not Spool. A child of Spool would share its
        // permission to use other apps, and its variables, which can hold keys.
        let mut command = Command::new("/usr/bin/open");
        command.env_clear().arg("-g");
        command
            .args((!shown).then_some("-j"))
            .args(afresh.then_some("-n"));
        let out = command.arg(app).output()?;
        let why = String::from_utf8_lossy(&out.stderr);
        ensure!(
            out.status.success(),
            "macOS could not start this app: {}",
            why.trim()
        );
        self.fresh = afresh.then(|| app.into());
        Ok(())
    }

    fn quit(&mut self) -> Result<()> {
        for (signal, seconds) in [(libc::SIGTERM, 3), (libc::SIGKILL, 1)] {
            // SAFETY: only processes that were started from the agent's own copy.
            for process in self.processes() {
                unsafe { libc::kill(process, signal) };
            }
            let end = Instant::now() + Duration::from_secs(seconds);
            while Instant::now() < end {
                if self.processes().is_empty() {
                    return Ok(());
                }
                sleep(Duration::from_millis(50));
            }
        }
        bail!("The app did not quit.")
    }

    fn leash(&self) -> Result<()> {
        const WATCH: &str = "while kill -0 $1 && kill -0 $2; do sleep 1; done; kill $1";
        let words = [self.process.to_string(), std::process::id().to_string()];
        let mut command = Command::new("/bin/sh");
        command.args(["-c", WATCH, "sh"]).args(words);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // In a group of its own it survives when a whole run is ended at once.
        command.process_group(0).spawn()?;
        Ok(())
    }

    fn picture(&self, window: u32, to: &Path) -> Result<()> {
        ensure!(
            unsafe { (self.system.CGPreflightScreenCaptureAccess)() },
            PICTURES
        );
        // The number comes from the app, which could name the window of another one.
        ensure!(
            self.owners(THIS_WINDOW, window).contains(&self.process),
            "The app has no such window on screen."
        );
        let mut command = Command::new("/usr/sbin/screencapture");
        command.args(["-x", "-o", &format!("-l{window}")]).arg(to);
        ensure!(
            command.status()?.success() && to.metadata().is_ok_and(|m| m.len() > 0),
            "macOS took no picture of this window."
        );
        // A build can leave a file panel out of what it tells about its windows.
        let others = self.owners(ALL_WINDOWS, 0).into_iter();
        let mut others = others.filter(|p| *p != self.process);
        if self.installed.is_none() && others.any(|p| self.whose(p) != Owner::Other) {
            fs::remove_file(to)?;
            bail!(
                "macOS had a panel open in this app, and that is not for agents. Open the app \
                 afresh to take a picture."
            );
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/support/fenced.rs"]
mod fenced;

#[cfg(test)]
mod tests {
    use super::fenced::{fenced, skipped};
    use super::*;
    use std::{io::Write, process::Child};

    /// Does nothing, and turns into a program of Apple when it is told to.
    const RUN: &str = r#"
        #include <unistd.h>
        int main(void) {
            char told;
            if (read(0, &told, 1) == 1) execl("/bin/sleep", "sleep", "60", (char *)0);
            return sleep(MINUTES * 60);
        }"#;

    struct Running(Child);

    impl Running {
        fn new(app: &Path) -> Self {
            let mut command = Command::new(program(app).unwrap());
            Running(command.stdin(Stdio::piped()).spawn().unwrap())
        }

        fn id(&self) -> i32 {
            self.0.id() as i32
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Two apps with a program of their own. The agent built one of them. They stay,
    /// and macOS clears its folder for such files itself. It looks through a new app
    /// while that starts. If the app goes away meanwhile, the service that looks can
    /// crash, and if that happens often, no program starts any more.
    fn apps() -> (PathBuf, PathBuf) {
        let folder = tempfile::tempdir().unwrap().keep();
        let root = folder.canonicalize().unwrap();
        fs::write(root.join("run.c"), RUN).unwrap();
        let app = |name: &str, minutes: &str| {
            let app = root.join(name);
            let run = app.join("Contents/MacOS/Run");
            fs::create_dir_all(run.parent().unwrap()).unwrap();
            let info = "<plist version=\"1.0\"><dict><key>CFBundleExecutable</key>\
                        <string>Run</string></dict></plist>";
            fs::write(app.join("Contents/Info.plist"), info).unwrap();
            let (mut make, mut sign) = (Command::new("cc"), Command::new("codesign"));
            make.args([minutes, "-o"]).arg(&run).arg(root.join("run.c"));
            for step in [&mut make, sign.args(["-f", "-s", "-"]).arg(&run)] {
                let out = step.output().unwrap();
                assert!(out.status.success(), "{out:?}");
            }
            app
        };
        let (mine, theirs) = (
            app("Mine.app", "-DMINUTES=1"),
            app("Theirs.app", "-DMINUTES=2"),
        );
        (mine, theirs)
    }

    /// Put another program into an app, so that there is one at any moment.
    fn exchange(run: &Path, make: impl FnOnce(&Path)) {
        let new = run.with_extension("new");
        make(&new);
        fs::rename(new, run).unwrap();
    }

    #[test]
    fn a_hard_link_never_makes_somebody_elses_app_a_build() {
        let (mine, theirs) = apps();
        let mut running = Running::new(&theirs);
        let link = mine.join("Contents/MacOS/Run");
        exchange(&link, |new| {
            fs::hard_link(program(&theirs).unwrap(), new).unwrap();
        });
        // macOS calls a program by the name that was used last.
        fs::read(&link).unwrap();
        let mut mac = Mac::load().unwrap();
        let why = mac.attach(&mine, true).unwrap_err().to_string();
        assert!(why.contains("is a hard link"), "{why}");
        // Nor would it be one if the link was made right after that check. Then
        // only what Spool started from there quits.
        assert!(mac.processes().is_empty());
        let mut started = Running::new(&mine);
        mac.fresh = Some(mine.clone());
        mac.attach(&mine, true).unwrap_err();
        assert!(!started.0.wait().unwrap().success());
        assert!(running.0.try_wait().unwrap().is_none());
    }

    #[test]
    fn a_build_is_judged_by_what_runs_and_quits_only_if_spool_started_it() {
        if fenced() {
            return skipped("a sandbox keeps the check of a signature from working");
        }
        let (mine, theirs) = apps();
        let mut mac = Mac::load().unwrap();
        assert!(!mac.attach(&mine, true).unwrap());
        let mut running = Running::new(&mine);
        assert!(mac.attach(&mine, true).unwrap());
        // Built again while it runs, it is still the same process.
        exchange(&program(&mine).unwrap(), |new| {
            fs::copy(program(&theirs).unwrap(), new).unwrap();
        });
        assert!(mac.attach(&mine, true).unwrap());
        let apple = Running(Command::new("/bin/sleep").arg("60").spawn().unwrap());
        assert_ne!(mac.signer(apple.id()), 0);
        // Nothing here is signed for other people, so turn the rule around.
        let rule = mac.string("anchor apple");
        let make = mac.system.SecRequirementCreateWithString;
        assert_eq!(unsafe { make(rule, 0, &mut mac.rule) }, 0);
        let why = mac.attach(&mine, true).unwrap_err().to_string();
        assert!(why.contains("not a build that agents may use"), "{why}");
        assert!(running.0.try_wait().unwrap().is_none());
        mac.fresh = Some(mine.clone());
        mac.attach(&mine, true).unwrap_err();
        assert!(!running.0.wait().unwrap().success());
        // Where macOS can't tell whose a part is, there are only installed apps.
        mac.asks = None;
        let why = mac.attach(&mine, true).unwrap_err().to_string();
        assert!(why.contains("does not tell which process"), "{why}");
        let _running = Running::new(&mine);
        assert!(mac.attach(&mine, false).unwrap());
    }

    #[test]
    fn a_build_is_known_by_where_it_was_started_however_that_is_written() {
        if fenced() {
            return skipped("a sandbox keeps the check of a signature from working");
        }
        let (mine, _theirs) = apps();
        let app = mine.with_file_name("Caf\u{e9}.app");
        fs::rename(&mine, &app).unwrap();
        let run = program(&app).unwrap();
        let mut mac = Mac::load().unwrap();
        let mut found = |path: &str| {
            let _running = Running(Command::new(path).stdin(Stdio::piped()).spawn().unwrap());
            mac.attach(&app, true).unwrap()
        };
        // This is how macOS writes an accent when it starts an app.
        let run = run.to_str().unwrap();
        assert!(found(run) && found(&run.replace('\u{e9}', "e\u{301}")));
        // From another folder this would lead to another program.
        let here = std::env::current_dir().unwrap();
        let up = "/..".repeat(here.components().count() - 1);
        assert!(!found(&format!(".{up}{run}")));
    }

    #[test]
    fn an_app_that_turns_into_another_program_counts_as_gone() {
        if fenced() {
            return skipped("a sandbox keeps the check of a signature from working");
        }
        let (mine, _theirs) = apps();
        let mut mac = Mac::load().unwrap();
        let mut running = Running::new(&mine);
        assert!(mac.attach(&mine, true).unwrap() && mac.alive());
        running.0.stdin.take().unwrap().write_all(b"x").unwrap();
        while path(running.id()) != Path::new("/bin/sleep") {
            sleep(Duration::from_millis(10));
        }
        assert!(mac.look(Read::Short).unwrap().quit);
        mac.parts.push(unsafe { (mac.system.CFRetain)(mac.app) });
        assert!(mac.act(0, &Act::Select).is_err());
        assert!(!mac.attach(&mine, true).unwrap());
    }

    /// Made up by an app: a message goes to `real`, but it says `named`.
    fn made_up(real: i32, named: i32) -> Ref {
        let bytes = [
            &real.to_ne_bytes()[..],
            &named.to_ne_bytes(),
            b"ococ",
            &1u64.to_ne_bytes(),
        ]
        .concat();
        type Data = unsafe extern "C" fn(Ref, *const u8, isize) -> Ref;
        type Make = unsafe extern "C" fn(Ref) -> Ref;
        // SAFETY: both have these types.
        unsafe {
            let data: Data = std::mem::transmute(find("CFDataCreate").unwrap());
            let make: Make =
                std::mem::transmute(find("_AXUIElementCreateWithRemoteToken").unwrap());
            make(data(null(), bytes.as_ptr(), bytes.len() as isize))
        }
    }

    #[test]
    fn a_part_belongs_to_the_app_only_if_it_says_so_and_messages_go_there() {
        let mut mac = Mac::load().unwrap();
        let other = Running(Command::new("/bin/sleep").arg("60").spawn().unwrap());
        let (me, other) = (std::process::id() as i32, other.id());
        mac.process = me;
        assert_eq!(mac.owner(made_up(me, me)), Owner::App);
        for part in [made_up(other, me), made_up(me, other), null(), mac.yes] {
            assert_eq!(mac.owner(part), Owner::Other);
            // Nothing is asked of it, but it counts.
            mac.end = Instant::now() + READING;
            let read = mac.part(part, LEVELS, Read::Full).unwrap();
            assert!(read.foreign && read.role.is_empty());
            assert_eq!(mac.parts.pop(), Some(null()));
        }
        mac.asks = None;
        assert_eq!(mac.owner(made_up(me, other)), Owner::Panel);
    }

    #[test]
    fn only_a_service_of_macos_shows_something_in_an_app() {
        use Owner::{App, Other, Panel};
        let site = Path::new("/Applications/Site.app");
        // For a build and for the installed app.
        let judge = |program: &str| [None, Some(site)].map(|a| helper(Path::new(program), a));
        let service = |root: &str, name: &str| {
            judge(&format!(
                "{root}/XPCServices/{name}.xpc/Contents/MacOS/{name}"
            ))
        };
        let (web, panel) = ("com.apple.WebKit.WebContent", "com.apple.appkit.Panel");
        assert_eq!(service("/System/Library", web), [App; 2]);
        assert_eq!(
            service("/System/Volumes/Preboot/Cryptexes/OS", web),
            [App; 2]
        );
        assert_eq!(service("/System/Library", panel), [Panel; 2]);
        assert_eq!(
            service("/Applications/Site.app/Contents", web),
            [Other, App]
        );
        // Anybody can put a program there.
        for root in [
            "/Users/me/System",
            "/System/Volumes/Data",
            "/Applications/Site.app.app",
        ] {
            assert_eq!(
                [service(root, web), service(root, panel)],
                [[Other; 2]; 2],
                "{root}"
            );
        }
        assert_eq!(
            judge("/System/Applications/Mail.app/Contents/MacOS/Mail"),
            [Other; 2]
        );
    }

    #[test]
    fn an_answer_that_is_too_short_is_none() {
        let mac = Mac::load().unwrap();
        let values = [mac.yes; NAMES.len()];
        let some = |count: usize| {
            let make = mac.system.CFArrayCreate;
            mac.all(unsafe { make(null(), values.as_ptr(), count as isize, null()) })
        };
        assert!(some(NAMES.len()).is_some());
        assert!(some(NAMES.len() - 1).is_none() && some(0).is_none());
        assert!(mac.all(mac.yes).is_none() && mac.all(null()).is_none());
    }
}
