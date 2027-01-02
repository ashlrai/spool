//! Phones and chats that hear of what waits while nobody looks. The push that wakes a
//! phone is empty: its page then asks this computer what to show. So the company
//! behind the browser learns that something waits, and not what.
use super::*;
use crate::inbox::tell;

const ADAPTER: &str = include_str!("../../adapters/push.py");
/// How often it looks for something new. A test does not wait for that.
const LOOK: [Duration; 2] = [Duration::from_secs(20), Duration::from_millis(200)];
/// Where Safari, Chrome, Firefox and Edge take a push. Nothing goes anywhere else.
const SERVICES: [&str; 4] = [
    "push.apple.com",
    "fcm.googleapis.com",
    "push.services.mozilla.com",
    "notify.windows.com",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TellBody {
    /// Where this phone's browser takes a push, or an empty one to turn it off.
    endpoint: Option<String>,
    about: Option<tell::About>,
    quiet: Option<String>,
}

fn known(endpoint: &str) -> bool {
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-.".contains(&b);
    let parts = endpoint
        .strip_prefix("https://")
        .and_then(|rest| rest.split_once('/'));
    parts.is_some_and(|(host, path)| {
        let of = |name: &&str| host.strip_suffix(*name);
        let front = SERVICES.iter().find_map(of);
        endpoint.len() <= 2048
            && host.bytes().all(plain)
            && path.bytes().all(|b| b.is_ascii_graphic())
            && front.is_some_and(|front| front.is_empty() || front.ends_with('.'))
    })
}

fn openssl() -> Option<PathBuf> {
    // Git brings one to Windows and keeps it to itself.
    let with_git = || {
        let git = transport::program("git").filter(|_| cfg!(windows))?;
        let own = git.parent()?.parent()?.join("usr/bin/openssl.exe");
        own.is_file().then_some(own)
    };
    transport::program("openssl").or_else(with_git)
}

pub(super) fn watch(server: &Arc<Server>) {
    let server = Arc::downgrade(server);
    thread::spawn(move || {
        while let Some(server) = server.upgrade() {
            // The next look tries again.
            let _ = server.tell_away();
            let Serve {
                push_adapter,
                chat_adapter,
                ..
            } = &server.options;
            let look = LOOK[usize::from(push_adapter.is_some() || chat_adapter.is_some())];
            drop(server);
            thread::sleep(look);
        }
    });
}

impl Server {
    /// What waits, without all else that a page shows. It is asked for day and night.
    pub(super) fn inbox(&self) -> Result<Value> {
        let pool: Pool = spec::read(&self.pool)?;
        pool.validate()?;
        let report = overview::run(&pool, &self.state, overview::Options::waiting())?;
        Ok(self.away(&report))
    }

    /// All of them in one look, because each place that it does not name is forgotten.
    fn tell_away(&self) -> Result<()> {
        let mut devices = load(&self.state)?.devices;
        devices.retain(|d| d.push.is_some() || d.chat.is_some() && !d.muted);
        if devices.is_empty() {
            return Ok(());
        }
        let names: Vec<_> = devices.iter().map(|d| d.id.as_str()).collect();
        let Some((due, notice)) = tell::next(&self.state, &self.inbox()?, &names)? else {
            return Ok(());
        };
        devices.retain(|d| due.contains(&d.id));
        for chat in devices.iter().filter(|d| d.chat.is_some()) {
            // It counts once the adapter says that it arrived.
            tell::arrived(&self.state, &chat.id, false)?;
            self.notify(chat, &notice);
        }
        let phones = devices.into_iter().filter_map(|d| Some((d.id, d.push?)));
        let phones: BTreeMap<_, _> = phones.collect();
        for id in phones.keys() {
            // So that an end of this server now only means that it is said again.
            tell::arrived(&self.state, id, false)?;
        }
        if !phones.is_empty()
            && let Err(why) = self.wake(&phones)
        {
            // Nobody knows what became of any of them.
            for id in phones.keys() {
                tell::again(&self.state, id)?;
            }
            return Err(why);
        }
        Ok(())
    }

    /// Wake these phones. It says what became of each, and the key by which their
    /// browsers know this computer.
    fn wake(&self, phones: &BTreeMap<String, String>) -> Result<Value> {
        // The key is made once.
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().expect("push");
        let openssl =
            openssl().context("This computer has no openssl, which signs what goes to a phone")?;
        let script = match &self.options.push_adapter {
            Some(path) => fs::read_to_string(path)?,
            None => transport::with_runtime(ADAPTER),
        };
        let command = transport::isolated_python(&script).context("Python 3 is needed for that")?;
        let asked = json!({"openssl":openssl, "folder":self.state.join("push"), "to":phones});
        let out = transport::run(command, asked.to_string().as_bytes(), 60_000, 1 << 20)?;
        ensure!(out.success, "A phone could not be woken");
        let said: Value = transport::object(&out.stdout).context("unexpected push reply")?;
        for id in phones.keys() {
            match said["to"][id].as_str() {
                Some("sent") => tell::arrived(&self.state, id, true)?,
                Some("gone") => self.address(id, None)?,
                // After a pause it is tried again.
                _ => tell::again(&self.state, id)?,
            }
        }
        Ok(said)
    }

    fn address(&self, id: &str, push: Option<String>) -> Result<()> {
        let on = push.is_some();
        edit(&self.state, |book| {
            // A phone that was paired again is still one phone.
            let same = |d: &&mut Device| on && d.push == push;
            book.devices
                .iter_mut()
                .filter(same)
                .for_each(|d| d.push = None);
            let device = book.devices.iter_mut().find(|d| d.id == id);
            device.context("Pair this phone again")?.push = push;
            Ok(())
        })?;
        tell::turn(&self.state, &self.inbox()?, id, on)
    }

    /// What this phone is told, and the key that its browser asks for.
    pub(super) fn told(&self, device: &Device) -> Result<Value> {
        let mut told = tell::chosen(&self.state)?;
        told["on"] = json!(device.push.is_some());
        // The hours go by this clock, and the phone can be in another place.
        let minute = crate::leftover::wall(super::now()) / 60 % 1440;
        told["clock"] = json!(format!("{:02}:{:02}", minute / 60, minute % 60));
        told["key"] = self.wake(&BTreeMap::new())?["key"].take();
        Ok(told)
    }

    pub(super) fn tell_me(&self, body: TellBody, device: &Device) -> Result<Value> {
        self.log(&device.id, "tell", None);
        if body.about.is_some() || body.quiet.is_some() {
            tell::set(&self.state, body.about, body.quiet.as_deref())?;
        }
        match body.endpoint {
            Some(endpoint) if endpoint.is_empty() => self.address(&device.id, None)?,
            Some(endpoint) => {
                ensure!(
                    known(&endpoint),
                    "Spool does not know the push service of this browser"
                );
                self.address(&device.id, Some(endpoint.clone()))?;
                // The person sees at once whether it works.
                let sent = self.wake(&[(device.id.clone(), endpoint)].into())?;
                if sent["to"][&device.id] != "sent" {
                    self.address(&device.id, None)?;
                    anyhow::bail!("The push service did not take it. Try again later");
                }
            }
            None => {}
        }
        tell::chosen(&self.state)
    }

    /// What a phone shows that was just woken.
    pub(super) fn notice(&self) -> Result<Value> {
        tell::waits(&self.state, &self.inbox()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_push_goes_only_to_the_services_that_browsers_use() {
        for good in [
            "https://web.push.apple.com/QGuQyavXutnMH9",
            "https://fcm.googleapis.com/fcm/send/abc:APA91b",
            "https://updates.push.services.mozilla.com/wpush/v2/gAAAA",
            "https://wns2-par02p.notify.windows.com/w/?token=BQYAAA%3d",
        ] {
            assert!(known(good), "{good}");
        }
        for bad in [
            "",
            "https://fcm.googleapis.com",
            "http://fcm.googleapis.com/x",
            "https://evilpush.apple.com/x",
            "https://push.apple.com.evil.example/x",
            "https://evil.example/https://fcm.googleapis.com/x",
            "https://fcm.googleapis.com@evil.example/x",
            "https://evil.example\\.push.apple.com/x",
            "https://fcm.googleapis.com:8443/x",
            "https://127.0.0.1/x",
            "https://fcm.googleapis.com/x\r\nHost: a",
        ] {
            assert!(!known(bad), "{bad}");
        }
        assert!(!known(&format!(
            "https://web.push.apple.com/{}",
            "a".repeat(2048)
        )));
    }
}
