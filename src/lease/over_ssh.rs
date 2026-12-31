//! The way to a lease on another computer: this same program, started there over SSH. A question
//! is a line and so is its answer, and the connection stays open between them.
use super::{kept, pace};
use crate::{store::now, transport};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write, stdin, stdout},
    process::Child,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};

/// The longest line. A mission has at most 2 MB of files, and about as much goes at once.
const LONG: u64 = 64 << 20;
/// How long an answer may take. The laptop trusts the last one for twice as long, so it can still
/// ask once more on a new connection, as after a change of the network.
const PATIENCE: u64 = 10;
/// The same for one that has much to carry.
const MUCH: u64 = 120;
/// There is a question every few seconds. After a longer pause this computer slept, and the other
/// side has most likely hung up. To find that out would take long.
const PAUSE: u64 = 15;
/// Who asks nothing for so long is gone.
const GONE: Duration = Duration::from_secs(300);

/// Lines, up to the first one that is too long or has no end.
fn lines(from: impl Read + Send + 'static) -> Receiver<String> {
    let (tell, hear) = mpsc::channel();
    thread::spawn(move || {
        let mut from = BufReader::new(from);
        loop {
            let mut line = String::new();
            let read = from.by_ref().take(LONG).read_line(&mut line);
            if read.is_err() || !line.ends_with('\n') || tell.send(line).is_err() {
                return;
            }
        }
    });
    hear
}

/// Answers for this computer until the laptop hangs up.
pub(crate) fn serve(name: &str) -> Result<Value> {
    kept::name_ok(name)?;
    let asked = lines(stdin());
    while let Ok(line) = asked.recv_timeout(GONE) {
        let asked = serde_json::from_str(&line).unwrap_or_default();
        let mut out = stdout().lock();
        writeln!(out, "{}", kept::answer(name, &asked))?;
        out.flush()?;
    }
    // Whatever still waits for the input ends with this.
    Ok(Value::Null)
}

pub(crate) struct Talk {
    child: Child,
    questions: Sender<String>,
    answers: Receiver<String>,
    host: String,
    /// When it last answered. By the clock on the wall, because the other one can stand still
    /// while a computer sleeps.
    at: u64,
}

impl Drop for Talk {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Talk {
    fn begin(host: &str, name: &str) -> Result<Self> {
        let mut argv = transport::ssh(host);
        let options = [
            "-C",
            // It lasts as long as the work here, so it lends the other side nothing. A line that
            // died is noticed before the other computer takes over.
            "-oServerAliveInterval=5",
            "-oServerAliveCountMax=3",
            "-oForwardX11=no",
            "-oClearAllForwardings=yes",
            "-oPermitLocalCommand=no",
        ];
        argv.splice(1..1, options.map(String::from));
        argv.push(format!(
            r#"PATH="$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH" spool lease serve {name}"#
        ));
        let mut command = transport::holder(&argv, &transport::SSH_ENV.map(String::from))?;
        let mut child = transport::spawn(&mut command).context("cannot start ssh")?;
        let answers = lines(child.stdout.take().context("missing pipe")?);
        let mut input = child.stdin.take().context("missing pipe")?;
        let (questions, said) = mpsc::channel::<String>();
        // Beside the rest, because a line on which nothing moves takes only so much.
        thread::spawn(move || {
            said.iter()
                .try_for_each(|line| input.write_all(line.as_bytes()))
        });
        Ok(Self {
            child,
            questions,
            answers,
            host: host.into(),
            at: now(),
        })
    }

    fn ask(&mut self, asked: &Value, new: bool) -> Result<Value> {
        let much = asked["op"]
            .as_str()
            .is_some_and(|op| op.ends_with("_parts"));
        let seconds = match (much, new) {
            (true, _) => MUCH,
            // It has to connect first.
            (false, true) => 2 * PATIENCE,
            (false, false) => PATIENCE,
        };
        let end = Instant::now() + Duration::from_secs(seconds) / pace();
        let line = format!("{asked}\n");
        ensure!((line.len() as u64) < LONG, "a job is too big to send");
        // If it ended, the answers have an end too, and that says more.
        let _ = self.questions.send(line);
        loop {
            match self
                .answers
                .recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                Ok(line) => {
                    // The settings of a shell there can print something first.
                    if let Ok(answer) = serde_json::from_str::<Value>(&line)
                        && answer.is_object()
                    {
                        self.at = now();
                        return Ok(answer);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    bail!("{} does not answer over SSH", self.host)
                }
                Err(RecvTimeoutError::Disconnected) => return self.ended(),
            }
        }
    }

    /// Why it ended. `ssh` has a code of its own, and else it passes on that of the program.
    fn ended(&mut self) -> Result<Value> {
        let host = &self.host;
        let end = Instant::now() + Duration::from_secs(2);
        let code = loop {
            match self.child.try_wait()? {
                Some(status) => break status.code(),
                None if Instant::now() > end => break None,
                None => thread::sleep(Duration::from_millis(10)),
            }
        };
        match code {
            Some(255) => bail!(
                "{host} cannot be reached over SSH without a question. To see why: ssh \
                 -oBatchMode=yes {host} true"
            ),
            Some(126 | 127) => bail!(
                "a command over SSH finds no Spool on {host}. Install it there, into ~/.local/bin \
                 for example"
            ),
            // Nothing but an unknown command ends it like this before it answers.
            Some(2) => bail!("the Spool on {host} is too old to keep a lease. Update it there"),
            _ => bail!("{host} gave no answer over SSH"),
        }
    }
}

/// One question to the lease on that computer, on the line that is open or on a new one.
pub(crate) fn ask(line: &mut Option<Talk>, host: &str, name: &str, asked: &Value) -> Result<Value> {
    let once = |line: &mut Option<Talk>| {
        let new = line.is_none();
        let mut talk = match line.take() {
            Some(talk) => talk,
            None => Talk::begin(host, name)?,
        };
        let answer = talk.ask(asked, new)?;
        *line = Some(talk);
        Ok(answer)
    };
    if line
        .as_ref()
        .is_some_and(|talk| now().abs_diff(talk.at) > PAUSE)
    {
        *line = None;
    }
    let old = line.is_some();
    match once(line) {
        // Nobody knows whether it heard the question. Hearing it twice changes nothing.
        Err(_) if old => once(line),
        said => said,
    }
}
