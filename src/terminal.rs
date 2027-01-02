//! What Spool changes about a person's terminal, and that it is always as before
//! afterwards, also after Ctrl-C: keys that are not shown, and a picture that fills it.
use std::{
    io::{Write, stdout},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

/// The screen for programs that fill it, without a cursor and without long lines that
/// go on in the next row. Then what the background looks like, for whoever asks.
const FILL: &str = "\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[2J\x1b]11;?\x07";
const BACK: &str = "\x1b[?2026l\x1b[0m\x1b[?7h\x1b[?25h\x1b[?1049l";
static FILLED: AtomicBool = AtomicBool::new(false);

/// The terminal shows a picture as long as this is there.
pub struct Filled(());

impl Filled {
    /// None where the terminal cannot do it.
    pub fn new() -> Option<Self> {
        if !system::alone() {
            return None;
        }
        FILLED.store(true, Relaxed);
        let mut out = stdout().lock();
        let _ = out.write_all(FILL.as_bytes()).and_then(|()| out.flush());
        Some(Self(()))
    }
}

impl Drop for Filled {
    fn drop(&mut self) {
        system::show();
    }
}

pub use system::{hide, line, more, show, size};

#[cfg(unix)]
mod system {
    use super::{BACK, FILLED, Relaxed};
    use std::{
        io::{BufRead, Error, ErrorKind, Result, stdin},
        sync::OnceLock,
    };
    /// How the terminal was, and what Ctrl-Z did.
    static BEFORE: OnceLock<(libc::termios, libc::sighandler_t)> = OnceLock::new();

    extern "C" fn leave(signal: libc::c_int) {
        show();
        // SAFETY: both calls are async-signal-safe. The signal arrives again
        // once this returns, and ends Spool.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
    }

    /// The terminal as it was, without some of what it does for a person.
    fn without(flags: libc::tcflag_t, how: libc::c_int) {
        if let Some((mut now, _)) = BEFORE.get().copied() {
            now.c_lflag &= !flags;
            if flags & libc::ICANON != 0 {
                // What is there comes at once, and without anything it waits.
                (now.c_cc[libc::VMIN], now.c_cc[libc::VTIME]) = (1, 0);
            }
            // SAFETY: async-signal-safe, with a pointer to a live value.
            unsafe { libc::tcsetattr(0, how, &now) };
        }
    }

    /// Each key arrives at once and is not shown.
    fn keys() -> bool {
        // SAFETY: termios is plain data, and the pointer is to a live value.
        unsafe {
            let mut now: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut now) != 0 {
                return false;
            }
            // After Ctrl-Z a shell would show the keys, or leave the picture on the screen.
            let _ = BEFORE.set((now, libc::signal(libc::SIGTSTP, libc::SIG_IGN)));
            let leave = leave as extern "C" fn(libc::c_int) as libc::sighandler_t;
            for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT] {
                libc::signal(signal, leave);
            }
        }
        without(libc::ECHO | libc::ICANON, libc::TCSANOW);
        true
    }

    /// What a person types or pastes is not shown. `line` reads it.
    pub fn hide() {
        keys();
    }

    /// The line that a person types or pastes, and whether something came right after it.
    /// A terminal that edits lines itself cuts one at 4,095 letters, and on a Mac at 1,024,
    /// without a word. So this takes back what was typed wrong.
    pub fn line() -> Result<(String, bool)> {
        let set = |at: usize| BEFORE.get().map(|(before, _)| before.c_cc[at]);
        let (erase, kill, end) = (set(libc::VERASE), set(libc::VKILL), set(libc::VEOF));
        let (mut line, mut input) = (vec![], stdin().lock());
        let after = loop {
            let part = match input.fill_buf() {
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                part => part?,
            };
            let long = part.len();
            // Up to where it was read, and whether that is the end.
            let (mut read, mut over) = (0, long == 0);
            for byte in part {
                read += 1;
                match *byte {
                    b'\n' => over = true,
                    key if Some(key) == end => over = true,
                    key if Some(key) == kill => line.clear(),
                    key if Some(key) == erase => {
                        // Of a letter with several bytes, all but the first begin like this.
                        while line.pop().is_some_and(|byte| byte & 0xC0 == 0x80) {}
                    }
                    key => line.push(key),
                }
                if over {
                    break;
                }
            }
            input.consume(read);
            if over {
                break read < long;
            }
        };
        let line = String::from_utf8(line)
            .map_err(|_| Error::new(ErrorKind::InvalidData, "expected text"))?;
        Ok((line, after))
    }

    /// The same for a picture that fills the terminal.
    pub fn alone() -> bool {
        keys()
    }

    pub fn show() {
        let mut how = libc::TCSANOW;
        if FILLED.swap(false, Relaxed) {
            // SAFETY: async-signal-safe, with the length of the text.
            unsafe { libc::write(1, BACK.as_ptr().cast(), BACK.len()) };
            // The shell should not get keys that were meant for the picture.
            how = libc::TCSAFLUSH;
        }
        without(0, how);
        if let Some((_, stop)) = BEFORE.get() {
            // SAFETY: async-signal-safe, with what was set before.
            unsafe { libc::signal(libc::SIGTSTP, *stop) };
        }
    }

    /// Columns and rows of the terminal that standard output goes to.
    pub fn size() -> Option<(usize, usize)> {
        // SAFETY: the kernel fills a struct that lives here.
        let mut size: libc::winsize = unsafe { std::mem::zeroed() };
        let told = unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &raw mut size) };
        (told == 0 && size.ws_col > 0).then_some((size.ws_col.into(), size.ws_row.into()))
    }

    /// Throw away what was pasted after the first line. The shell would show
    /// it, run it and remember it. Over a slow connection a paste comes in
    /// parts, so once there is more, also some that `line` took already, wait
    /// longer for the rest.
    pub fn more(after: bool) -> bool {
        // Otherwise a last line without an end would not count as waiting.
        without(libc::ECHO | libc::ICANON, libc::TCSANOW);
        let mut more = after;
        while waiting(if more { 1000 } else { 300 }) {
            more = true;
            // SAFETY: descriptor 0 is this terminal.
            if unsafe { libc::tcflush(0, libc::TCIFLUSH) } != 0 {
                break;
            }
        }
        more
    }

    /// Whether anything arrives in time. `poll` cannot watch /dev/tty on a Mac.
    fn waiting(milliseconds: libc::suseconds_t) -> bool {
        // SAFETY: a set of descriptors is plain data, and every pointer is to
        // a live value.
        unsafe {
            let mut input: libc::fd_set = std::mem::zeroed();
            libc::FD_SET(0, &mut input);
            let mut time = libc::timeval {
                tv_sec: 0,
                tv_usec: milliseconds * 1000 - 1,
            };
            let none = std::ptr::null_mut();
            libc::select(1, &mut input, none, none, &mut time) > 0
        }
    }
}

#[cfg(windows)]
mod system {
    use super::{BACK, FILLED, Relaxed};
    use std::{
        io::{Write, stdout},
        process::Command,
        sync::OnceLock,
    };
    use windows_sys::{
        Win32::System::Console::{
            CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT,
            ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetConsoleScreenBufferInfo,
            GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCtrlHandler,
            SetConsoleMode,
        },
        core::BOOL,
    };
    /// How the console read and wrote before.
    static BEFORE: OnceLock<(CONSOLE_MODE, CONSOLE_MODE)> = OnceLock::new();

    pub fn hide() {
        let _ = Command::new("stty").arg("-echo").status();
    }

    pub fn line() -> std::io::Result<(String, bool)> {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        Ok((line, false))
    }

    pub fn more(after: bool) -> bool {
        after
    }

    /// Whoever closes the window or presses Ctrl-C ends Spool, right after this.
    unsafe extern "system" fn leave(_: u32) -> BOOL {
        show();
        0
    }

    pub fn alone() -> bool {
        let (mut input, mut output) = (0, 0);
        // SAFETY: every pointer is to a live value, and the handles are this process's own.
        unsafe {
            let (from, to) = (
                GetStdHandle(STD_INPUT_HANDLE),
                GetStdHandle(STD_OUTPUT_HANDLE),
            );
            if GetConsoleMode(from, &mut input) == 0 || GetConsoleMode(to, &mut output) == 0 {
                return false;
            }
            let _ = BEFORE.set((input, output));
            SetConsoleCtrlHandler(Some(leave), 1);
            SetConsoleMode(from, input & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT));
            SetConsoleMode(to, output | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0
        }
    }

    pub fn show() {
        if !FILLED.swap(false, Relaxed) {
            let _ = Command::new("stty").arg("echo").status();
            return;
        }
        let mut out = stdout();
        let _ = out.write_all(BACK.as_bytes()).and_then(|()| out.flush());
        if let Some((input, output)) = BEFORE.get() {
            // SAFETY: the handles are this process's own.
            unsafe {
                SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), *input);
                SetConsoleMode(GetStdHandle(STD_OUTPUT_HANDLE), *output);
            }
        }
    }

    pub fn size() -> Option<(usize, usize)> {
        // SAFETY: plain data that the console fills.
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        let told =
            unsafe { GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut info) };
        let window = info.srWindow;
        let long = |from: i16, to: i16| usize::try_from(i32::from(to) - i32::from(from) + 1).ok();
        (told != 0).then_some((
            long(window.Left, window.Right)?,
            long(window.Top, window.Bottom)?,
        ))
    }
}
