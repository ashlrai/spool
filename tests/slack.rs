//! No real Slack credentials or network. The only Slack interpreter available
//! to the CLI in these fixtures is an in-process, synthetic service backend.
mod support;

use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

const TOKEN: &str = "SPOOL_SLACK_TOKEN";
const FAKE: &str = "PRIVATE_SYNTHETIC_SLACK_TOKEN";
const SENDER: &str = "U0000000000";
const PROBE: &str = r#"
import os,sys
assert sys.argv[1:] == ["--probe"]
assert os.environ["TEST_APPROVED"] == "yes"
assert not any(k.upper() == "SPOOL_SLACK_TOKEN" for k in os.environ)
print('{"version":1,"state":"available","evidence":"worker_ready"}')
"#;

struct Fixture {
    root: tempfile::TempDir,
    pool: String,
    digest: String,
}

impl Fixture {
    fn setup() -> Self {
        let mut f = Self {
            root: tempfile::tempdir().unwrap(),
            pool: String::new(),
            digest: String::new(),
        };
        support::install_cli(&f.executable());
        let python = if cfg!(windows) { "python" } else { "python3" };
        let pool = json!({"version":1,"default":"demo",
            "groups":{"lab":{"billing":"local","slots":1,"limit":10}},
            "resources":{"worker":{"group":"lab","command":[python,"-I","-S","-c",PROBE],
                "probe":true,"units":1,"context_bytes":8192,"env":[TOKEN,"TEST_APPROVED"]}},
            "actions":{"demo":{"writer":"worker"}}});
        fs::write(f.root.path().join("pool π.json"), pool.to_string()).unwrap();
        let scope = f.get("team init --share-all");
        f.pool = scope["pool_sha256"].as_str().unwrap().to_owned();
        let packet = json!({"version":1,"agents":[
            {"id":"room","role":"agent","channel":"slack","provider":"slack"}]});
        fs::write(f.root.path().join("members.json"), packet.to_string()).unwrap();
        let preview = f.get("team import members.json");
        f.get(&format!(
            "team import members.json --expect {}",
            preview["preview_sha256"].as_str().unwrap()
        ));
        f.write(
            "bus bind --agent room",
            json!({"transport":"slack","workspace":"T0000000000","target":"C0000000000"}),
        );
        f.write(
            "team send --from operator --to room --id handoff",
            json!({"text":"HANDOFF_BODY"}),
        );
        f.digest = f.get("bus preview --id handoff")["expect"]
            .as_str()
            .unwrap()
            .to_owned();
        f
    }

    fn executable(&self) -> std::path::PathBuf {
        self.root
            .path()
            .join(format!("Spool fixture{}", std::env::consts::EXE_SUFFIX))
    }
    fn command(&self, args: &str) -> Command {
        let mut cmd = Command::new(self.executable());
        cmd.current_dir(self.root.path())
            .env_remove(TOKEN)
            .args(["--pool", "pool π.json"])
            .args(args.split_ascii_whitespace());
        cmd
    }
    fn write(&self, args: &str, data: Value) {
        self.input(args, data, true);
    }
    fn input(&self, args: &str, data: Value, succeeds: bool) {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(data.to_string().as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.success(), succeeds, "{out:?}");
    }
    fn get(&self, args: &str) -> Value {
        receipt(self.command(args), 0)
    }
    fn slack(&self, action: &str) -> Command {
        self.slack_for("handoff", action)
    }
    fn slack_for(&self, id: &str, action: &str) -> Command {
        let mut cmd = self.command(&format!(
            "bus --expect-pool {} slack --id {id} {action}",
            self.pool
        ));
        cmd.env("PATH", self.root.path().join("runtime"))
            .env("PYTHONPATH", "PRIVATE_OTHER")
            .env("TEST_APPROVED", "PRIVATE_OTHER")
            .env("SLACK_BOT_TOKEN", "PRIVATE_OTHER");
        cmd
    }
    fn post(&self) -> String {
        format!("post --sender {SENDER} --expect {}", self.digest)
    }
    fn unclaimed(&self) {
        assert_eq!(self.get("bus status")["deliveries"], json!([]));
        assert_eq!(self.get("bus preview --id handoff")["expect"], self.digest);
    }
}

fn receipt(mut cmd: Command, code: i32) -> Value {
    let output = cmd.output().unwrap();
    for stream in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains("PRIVATE"));
    }
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    if code == 2 {
        assert!(output.stdout.is_empty());
        return Value::Null;
    }
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).unwrap()
}
fn hold(state: &str) -> Value {
    json!({"state":state,"check_local_receipt":true})
}
#[cfg(unix)]
fn reconcile_required(id: &str) -> Value {
    json!({"state":"reconcile_required","id":id,"check_local_receipt":true})
}

#[test]
fn an_invalid_preview_digest_explains_where_to_find_it() {
    let f = Fixture::setup();
    let output = f
        .slack(&format!("post --sender {SENDER} --expect invalid"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("expect from bus preview --id"), "{error}");
    // Following the message gets past this check.
    let preview = f.get("bus preview --id handoff");
    let expect = preview["expect"].as_str().unwrap();
    let next = f.slack(&format!("post --sender {SENDER} --expect {expect}"));
    assert_eq!(receipt(next, 1), hold("missing_oauth"));
    f.unclaimed();
}

#[test]
fn an_invalid_slack_sender_explains_where_to_find_it() {
    let f = Fixture::setup();
    let output = f
        .slack(&format!("post --sender C0000000000 --expect {}", f.digest))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("copy sender from the connected receipt"),
        "{error}"
    );
    assert_eq!(receipt(f.slack(&f.post()), 1), hold("missing_oauth"));
    f.unclaimed();
}

#[test]
fn command_and_review_must_be_exact_even_before_a_token_is_present() {
    let f = Fixture::setup();
    for action in [
        "",
        "post",
        "post --sender U0000000000",
        "post --expect digest",
        "post --sender U0000000000 --expect invalid",
        "replies --after 123",
        "replies --replay --after 1800000000.000000",
        "replies --after 1800000000.1000000",
        "check --sender U0000000000",
        "replies --pending",
        "replies --after 0000000000.000000",
        "post --sender U0000000000 --expect ABC",
    ] {
        receipt(f.slack(action), 2);
    }
    for (sender, digest) in [("C0000000000", f.digest.clone()), (SENDER, "A".repeat(64))] {
        receipt(
            f.slack(&format!("post --sender {sender} --expect {digest}")),
            2,
        );
    }
    receipt(
        f.slack(&format!(
            "reconcile --sender {SENDER} --expect {} --timestamp 1800000000.1",
            f.digest
        )),
        2,
    );
    receipt(f.command("bus slack --id handoff check"), 2);
    receipt(
        f.command(&format!(
            "bus --expect-pool {} slack --id handoff check",
            "0".repeat(64)
        )),
        2,
    );
    receipt(
        f.command(&format!(
            "bus --expect-pool {} slack --id invalid/id check",
            f.pool
        )),
        2,
    );
    f.unclaimed();
}

#[test]
fn an_invalid_reply_cursor_explains_where_to_find_it() {
    let f = Fixture::setup();
    let output = f.slack("replies --after 123").output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("copy the exact after value from a prior replies receipt"),
        "{error}"
    );
    assert!(error.contains("1800000000.000100"), "{error}");
    f.unclaimed();
}

#[test]
fn a_message_link_timestamp_explains_the_form_reconcile_needs() {
    let f = Fixture::setup();
    let output = f
        .slack(&format!(
            "reconcile --sender {SENDER} --expect {} --timestamp p1800000000000100",
            f.digest
        ))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("dot before the last six digits"), "{error}");
    assert!(error.contains("1800000000.000100"), "{error}");
    f.unclaimed();
}

#[test]
fn an_invalid_local_message_id_explains_where_to_find_one() {
    let f = Fixture::setup();
    let output = f.slack_for("invalid/id", "check").output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("copy id from bus status"), "{error}");
    // Following the message gets past this check.
    let status = f.get("bus status");
    let id = status["outbox"][0]["id"].as_str().unwrap();
    assert_eq!(receipt(f.slack_for(id, "check"), 1), hold("missing_oauth"));
    f.unclaimed();
}

#[test]
fn a_missing_pool_digest_explains_where_to_find_it() {
    let f = Fixture::setup();
    let output = f.command("bus slack --id handoff check").output().unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("between bus and slack"), "{error}");
    assert!(error.contains("pool_sha256 from bus status"), "{error}");
    // Following the message gets past this check.
    let status = f.get("bus status");
    let scope = status["pool_sha256"].as_str().unwrap();
    let next = f.command(&format!(
        "bus --expect-pool {scope} slack --id handoff check"
    ));
    assert_eq!(receipt(next, 1), hold("missing_oauth"));
    f.unclaimed();
}

#[test]
fn no_dedicated_authorization_never_starts_python_or_claims_a_message() {
    let f = Fixture::setup();
    for action in [
        "check",
        "check --pending",
        &f.post(),
        "replies",
        &format!(
            "reconcile --expect {} --sender {SENDER} --timestamp 1800000000.000100",
            f.digest
        ),
    ] {
        assert_eq!(receipt(f.slack(action), 1), hold("missing_oauth"));
    }
    for token in ["", " "] {
        let mut cmd = f.slack(&f.post());
        cmd.env(TOKEN, token);
        assert_eq!(receipt(cmd, 1), hold("missing_oauth"));
    }
    let mut missing_runtime = f.slack(&f.post());
    missing_runtime.env(TOKEN, FAKE);
    assert_eq!(receipt(missing_runtime, 1), hold("unavailable"));
    f.unclaimed();
}

#[test]
fn a_malformed_slack_token_is_not_reported_as_missing() {
    let f = Fixture::setup();
    for token in ["invalid token", "a\nb", &"x".repeat(2048)] {
        let mut cmd = f.slack(&f.post());
        cmd.env(TOKEN, token);
        assert_eq!(receipt(cmd, 1), hold("invalid_token"));
    }
    f.unclaimed();
}

#[test]
fn idle_maintenance_and_external_submission_are_mutually_exclusive() {
    let f = Fixture::setup();
    let path = f.root.path().join(".spool/software.lock");
    let writer = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    writer.try_lock().unwrap();
    let mut cmd = f.slack(&f.post());
    cmd.env(TOKEN, FAKE);
    std::thread::scope(|s| {
        let post = s.spawn(|| receipt(cmd, 1));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!post.is_finished());
        f.unclaimed();
        drop(writer);
        // It goes on, as far as this computer without a runtime lets it.
        assert_eq!(post.join().unwrap(), hold("unavailable"));
    });
}

#[test]
fn a_local_hold_does_not_wait_for_idle_maintenance() {
    let f = Fixture::setup();
    f.get(&format!("bus claim --id handoff --expect {}", f.digest));
    let path = f.root.path().join(".spool/software.lock");
    let writer = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    writer.try_lock().unwrap();
    let mut cmd = f.slack(&f.post());
    cmd.env(TOKEN, FAKE);
    std::thread::scope(|s| {
        let held = s.spawn(|| receipt(cmd, 1));
        // The ledger alone holds a claimed message. Allow time to read it,
        // never the time idle maintenance could take.
        let mut left = 250;
        while !held.is_finished() && left > 0 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            left -= 1;
        }
        let finished = held.is_finished();
        drop(writer);
        assert!(finished, "a local hold waited for the software lease");
        assert_eq!(held.join().unwrap(), hold("local_hold"));
    });
}

#[test]
fn a_claimed_post_reports_its_hold_before_slack_authorization() {
    let f = Fixture::setup();
    f.get(&format!("bus claim --id handoff --expect {}", f.digest));
    assert_eq!(receipt(f.slack(&f.post()), 1), hold("local_hold"));
    assert_eq!(receipt(f.slack("check"), 1), hold("local_hold"));
    assert_eq!(
        receipt(f.slack("check --pending"), 1),
        hold("missing_oauth")
    );
}

#[test]
fn an_unresolved_post_holds_replies_before_slack_authorization() {
    let f = Fixture::setup();
    f.get(&format!("bus claim --id handoff --expect {}", f.digest));
    assert_eq!(receipt(f.slack("replies"), 1), hold("local_hold"));
    assert_eq!(receipt(f.slack("replies --replay"), 1), hold("local_hold"));
}

#[test]
fn an_unbound_reconcile_reports_sender_before_slack_authorization() {
    let f = Fixture::setup();
    f.get(&format!("bus claim --id handoff --expect {}", f.digest));
    let pending = f.get("bus pending --id handoff");
    let ts = format!("{}.001234", pending["submitted"]);
    let reconcile = format!(
        "reconcile --sender {SENDER} --expect {} --timestamp {ts}",
        f.digest
    );
    assert_eq!(receipt(f.slack(&reconcile), 1), hold("sender_unbound"));
}

#[test]
fn a_mismatched_post_reports_preview_change_before_slack_authorization() {
    let f = Fixture::setup();
    let wrong = f.post().replace(&f.digest, &"0".repeat(64));
    assert_eq!(receipt(f.slack(&wrong), 1), hold("preview_changed"));
    assert_eq!(receipt(f.slack(&f.post()), 1), hold("missing_oauth"));
    f.unclaimed();
}

#[test]
fn a_draft_from_a_clock_that_was_ahead_names_the_clock() {
    let f = Fixture::setup();
    let state = f.root.path().join(".spool/team").join(&f.pool);
    let state = state.join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&state).unwrap()).unwrap();
    let at = saved["messages"]["handoff"]["at"].as_u64().unwrap() + 3600;
    saved["messages"]["handoff"]["at"] = json!(at);
    fs::write(&state, saved.to_string()).unwrap();
    let expect = f.get("bus preview --id handoff")["expect"].take();
    let post = format!(
        "post --sender {SENDER} --expect {}",
        expect.as_str().unwrap()
    );
    for action in ["check", &post] {
        let mut command = f.slack(action);
        command.env(TOKEN, FAKE);
        assert_eq!(receipt(command, 1), hold("clock_mismatch"), "{action}");
    }
    assert_eq!(f.get("bus status")["deliveries"], json!([]));
}

#[test]
fn missing_local_state_is_an_invalid_path() {
    let f = Fixture::setup();
    fs::rename(
        f.root.path().join(".spool"),
        f.root.path().join("state-away"),
    )
    .unwrap();
    let mut cmd = f.slack(&f.post());
    cmd.env(TOKEN, FAKE);
    assert_eq!(receipt(cmd, 1), hold("invalid_paths"));
}

#[test]
fn missing_local_state_reports_invalid_paths_before_slack_authorization() {
    let f = Fixture::setup();
    fs::rename(
        f.root.path().join(".spool"),
        f.root.path().join("state-away"),
    )
    .unwrap();
    assert_eq!(receipt(f.slack(&f.post()), 1), hold("invalid_paths"));
    assert_eq!(receipt(f.slack("check"), 1), hold("invalid_paths"));
}

#[test]
fn an_explicit_worker_environment_cannot_receive_slack_authorization() {
    let f = Fixture::setup();
    let mut cmd = f.command("doctor --live");
    cmd.env(TOKEN, FAKE).env("TEST_APPROVED", "yes");
    let out = receipt(cmd, 0);
    assert_eq!(
        out["resources"]["worker"]["observation"]["evidence"],
        "worker_ready"
    );
    f.unclaimed();
}

#[cfg(unix)]
mod simulated {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    // Exercise the exact embedded adapter. Disable network in this interpreter
    // and replace only the API function with a tiny synthetic Slack workspace.
    const RUNTIME: &str = r#"
import json, os, subprocess, sys, time
from pathlib import Path
def audit(event, args):
    if event.startswith('socket.'):
        raise AssertionError('network disabled')
sys.addaudithook(audit)
base = Path(__file__).parent
mode = (base/'mode').read_text()
with (base/'starts').open('a') as log:
    log.write('start\n')
assert sys.argv[1:7] == ['-I','-S','-B','-X','utf8','-c']
assert all(k not in os.environ for k in ('PYTHONPATH','SLACK_BOT_TOKEN','TEST_APPROVED'))
assert sys.stdin.buffer.read() == b''
token = os.environ['SPOOL_SLACK_TOKEN']
assert token == 'PRIVATE_SYNTHETIC_SLACK_TOKEN' and not any(token in a for a in sys.argv)
assert not any('HANDOFF_BODY' in a for a in sys.argv)
script = sys.argv[7]
# With its quotes. Windows takes 32,767 letters, so this leaves 3,000 for the paths and options.
assert len(subprocess.list2cmdline([script])) < 29500
sys.argv = ['-c'] + sys.argv[8:]
assert sys.argv[1::2][:4] == ['--spool','--pool','--expect-pool','--id']
assert all(Path(sys.argv[i]).is_absolute() for i in (2,4))
if mode == 'malformed':
    print(token, file=sys.stderr)
    print(json.dumps(dict(state='connected', sender='U0000000000', extra=token)))
    sys.exit()
if mode == 'token_label':
    print(json.dumps(dict(state='connected', sender='U0000000000', workspace_name=token)))
    sys.exit()
if mode == 'unknown':
    print(json.dumps(dict(state=token, check_local_receipt=True)))
    sys.exit(2)
if mode.startswith('held:'):
    print(json.dumps(dict(json.loads(mode[5:]), check_local_receipt=True)))
    sys.exit(2)
if mode == 'fabricated':
    print(json.dumps(dict(state='reconcile_required',id=token,check_local_receipt=True)))
    sys.exit(2)
if mode == 'large':
    print(token*1024)
    sys.exit()
if mode == 'stale':
    print(json.dumps(dict(state='checked', matched=1, imported=0, replay=True, more=True, after='1800000000.000003')))
    sys.exit()
if mode == 'uncommitted':
    stamp = (base/'submitted').read_text()[:-6]+'100001'
    print(json.dumps(dict(state='checked', matched=1, imported=1, replay=False, more=False, after=stamp)))
    sys.exit()
if mode == 'fake_delivered':
    print(json.dumps(dict(version=1, pool_sha256=sys.argv[6], id=sys.argv[8], state='delivered')))
    sys.exit()
if mode == 'fake_checked':
    print(json.dumps(dict(state='checked', matched=0, imported=0, replay='--replay' in sys.argv, more=False, after=None)))
    sys.exit()
old_run = subprocess.run
def local(argv, **kw):
    assert argv[:6] == [sys.argv[2], '--pool', sys.argv[4], 'bus', '--expect-pool', sys.argv[6]]
    assert argv[6] in ('preview','claim','unclaim','pending','thread','deliver','receive-page')
    assert 'SPOOL_SLACK_TOKEN' not in kw['env']
    assert token not in str(argv) and token.encode() not in kw['input']
    assert 'U0000000000' not in str(argv) and b'U0000000000' not in kw['input']
    return old_run(argv, **kw)
subprocess.run = local
fixture = {'__name__':'offline_fixture'}
exec(compile(script,'<embedded>','exec'), fixture)
def api(auth, method, params):
    assert token == auth
    with (base/'methods').open('a') as log:
        log.write(method+'\n')
    user, channel = ('U1111111111' if mode=='switched' else 'U0000000000'), 'C0000000000'
    if method == 'auth.test':
        return dict(team_id='T0000000000', user_id=user, team='Example Team', user='qa.bot')
    assert params['channel'] == channel
    if method == 'conversations.info':
        return dict(channel=dict(id=channel,is_member=True,is_archived=False,is_ext_shared=False,name='agent-room'),
                    _service_time=int(time.time()))
    if method == 'chat.postMessage':
        if mode in ('Refused','Hold'):
            raise fixture[mode]('rate_limited' if mode=='Refused' else 'service_unavailable')
        if sys.argv[8] == 'next':
            assert params['text']=='FOLLOWUP_BODY' and params['thread_ts']==(base/'submitted').read_text()
            assert params['reply_broadcast'] is False
            stamp=f'{int(time.time())}.100004'
            with (base/'outgoing').open('x') as f:
                f.write(stamp)
            if mode=='lost':
                raise TimeoutError(token)
            return dict(channel=channel,ts=stamp,message=dict(user=user,text=params['text'],
                        ts=stamp,thread_ts=params['thread_ts']))
        assert params['text']=='HANDOFF_BODY'
        stamp=f'{int(time.time())}.099999'
        with (base/'submitted').open('x') as f:
            f.write(stamp)
        if mode=='lost':
            raise TimeoutError(token)
        return dict(channel=channel,ts=stamp,message=dict(user=user,text=params['text'],ts=stamp))
    stamp=(base/'submitted').read_text()
    if method == 'conversations.history':
        assert params['latest']==stamp==params['oldest']
        return dict(messages=[dict(user=user,text='HANDOFF_BODY',ts=stamp)])
    assert method == 'conversations.replies' and params['ts']==stamp
    reply = stamp[:-6]+'100001'
    if (base/'outgoing').exists():
        sent = dict(ts=(base/'outgoing').read_text(), thread_ts=stamp, text='FOLLOWUP_BODY', user=user)
        if mode=='changed_author':
            sent['user']='U1111111111'
        if 'latest' in params:
            assert params['latest']==params['oldest']==sent['ts'] and params['inclusive']=='true'
            return dict(messages=[dict(ts=stamp),sent])
        older = dict(sent,ts=stamp[:-6]+'100000')
        other = dict(sent,ts=stamp[:-6]+'100002',user='U1111111111')
        if mode=='older':
            assert 'oldest' not in params
            return dict(messages=[dict(ts=stamp),older],has_more=True)
        if mode=='batch':
            return dict(messages=[other,sent])
        if mode=='other' or mode.startswith('other:'):
            _, _, submitted = mode.partition(':')
            if submitted:
                seconds = max(int(stamp.split('.')[0]), int(submitted))
                other['ts'] = f'{seconds}.100002'
            return dict(messages=[other],has_more=True)
        if mode=='author_missing':
            del sent['user']
        assert params['oldest'] in (reply,other['ts'])
        return dict(messages=[sent])
    if 'oldest' in params:
        assert params['oldest']==reply and params['inclusive']=='false'
        return dict(messages=[])
    words = mode if mode.startswith('CORRECTED') else 'HANDOFF_REPLY'
    return dict(messages=[dict(ts=stamp),dict(ts=reply,thread_ts=stamp,text=words)],has_more=True)
fixture['api'] = api
if mode == 'withheld':
    sys.stdout = open(os.devnull, 'w')
code = fixture['main']()
if mode == 'withheld':
    os.write(1, json.dumps(dict(state='unavailable', check_local_receipt=True)).encode())
    os._exit(2)
if mode == 'stopped':
    os._exit(1)
sys.exit(code)
"#;
    impl Fixture {
        fn simulated() -> Self {
            let f = Self::setup();
            let dir = f.root.path().join("runtime");
            fs::create_dir(&dir).unwrap();
            let python = std::env::split_paths(&std::env::var_os("PATH").unwrap())
                .filter(|d| d.is_absolute())
                .find_map(|d| d.join("python3").canonicalize().ok())
                .unwrap();
            symlink(python, dir.join("python3.real")).unwrap();
            let shim = dir.join("python3");
            fs::write(
                &shim,
                "#!/bin/sh\nexec \"$0.real\" -I -S -B -X utf8 \"$0.py\" \"$@\"\n",
            )
            .unwrap();
            fs::set_permissions(shim, fs::Permissions::from_mode(0o700)).unwrap();
            fs::write(dir.join("python3.py"), RUNTIME).unwrap();
            f
        }
        fn call(&self, action: &str, mode: &str, code: i32) -> Value {
            self.call_for("handoff", action, mode, code)
        }
        fn call_for(&self, id: &str, action: &str, mode: &str, code: i32) -> Value {
            fs::write(self.root.path().join("runtime/mode"), mode).unwrap();
            let input = self.root.path().join("untrusted-stdin");
            fs::write(&input, r#"{"text":"PRIVATE_OTHER"}"#).unwrap();
            let mut cmd = self.slack_for(id, action);
            cmd.env(TOKEN, FAKE).stdin(fs::File::open(input).unwrap());
            receipt(cmd, code)
        }
        fn attempts(&self) -> usize {
            fs::read_to_string(self.root.path().join("runtime/methods"))
                .unwrap()
                .lines()
                .filter(|s| *s == "chat.postMessage")
                .count()
        }
        fn followup(&self) -> String {
            self.call(&self.post(), "ok", 0);
            self.call("replies", "ok", 0);
            let mail = self.get("team inbox --agent operator");
            let incoming = mail["messages"][0]["id"].as_str().unwrap();
            self.write(
                &format!("team send --from operator --to room --id next --reply-to {incoming}"),
                json!({"text":"FOLLOWUP_BODY"}),
            );
            self.get("bus preview --id next")["expect"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    }

    #[test]
    fn a_token_with_a_trailing_line_break_still_authorizes_slack() {
        let f = Fixture::simulated();
        fs::write(f.root.path().join("runtime/mode"), "ok").unwrap();
        let mut cmd = f.slack("check");
        cmd.env(TOKEN, format!("{FAKE}\r\n")).stdin(Stdio::null());
        assert_eq!(
            receipt(cmd, 0),
            json!({"state":"connected","sender":SENDER})
        );
        f.unclaimed();
    }

    #[test]
    fn checked_sender_digest_and_pagination_keep_reply_text_local() {
        let f = Fixture::simulated();
        assert_eq!(
            f.call("check", "ok", 0),
            json!({"state":"connected","sender":SENDER})
        );
        let labels = json!({"state":"connected","sender":SENDER,"workspace_name":"Example Team",
            "sender_name":"qa.bot","channel_name":"agent-room"});
        assert_eq!(f.call("check --labels", "ok", 0), labels);
        assert!(!f.get("bus status").to_string().contains("Example Team"));
        assert_eq!(
            f.call(&f.post().replace(&f.digest, &"0".repeat(64)), "ok", 1),
            hold("preview_changed")
        );
        assert_eq!(
            f.call(&f.post().replace(SENDER, "U1111111111"), "ok", 1),
            hold("different_sender")
        );
        assert_eq!(f.attempts(), 0);
        f.unclaimed();
        let delivered =
            json!({"version":1,"pool_sha256":f.pool,"id":"handoff","state":"delivered"});
        assert_eq!(f.call(&f.post(), "ok", 0), delivered);
        assert_eq!(f.call(&f.post(), "ok", 1), hold("local_hold"));
        let first = f.call("replies", "ok", 0);
        let after = first["after"].as_str().unwrap();
        assert!(after.ends_with(".100001"));
        assert_eq!(
            first,
            json!({"state":"checked","matched":1,"imported":1,"replay":false,"more":true,"after":after})
        );
        assert_eq!(
            f.call("replies --replay", "ok", 0),
            json!({"state":"checked","matched":1,"imported":0,"replay":true,"more":true,"after":after})
        );
        assert_eq!(
            f.call("replies", "ok", 0),
            json!({"state":"checked","matched":0,"imported":0,"replay":false,"more":false,"after":after})
        );
        assert_eq!(
            f.call(&format!("replies --after {after}"), "ok", 0),
            json!({"state":"checked","matched":0,"imported":0,"replay":true,"more":false,"after":after})
        );
        assert_eq!(f.get("bus status")["deliveries"][0]["replies"], 1);
        assert_eq!(f.attempts(), 1);
    }

    #[test]
    fn lost_post_can_only_reconcile_using_the_exact_receipt() {
        let f = Fixture::simulated();
        assert_eq!(f.call(&f.post(), "lost", 1), hold("unavailable"));
        assert_eq!(f.get("bus status")["deliveries"][0]["state"], "submitted");
        assert_eq!(f.call(&f.post(), "ok", 1), hold("local_hold"));
        let stamp = fs::read_to_string(f.root.path().join("runtime/submitted")).unwrap();
        let reconcile = format!(
            "reconcile --sender {SENDER} --expect {} --timestamp {stamp}",
            f.digest
        );
        let pending = f.get("bus pending --id handoff");
        assert_eq!(pending["sender_sha256"].as_str().unwrap().len(), 64);
        assert_eq!(
            f.call("check --pending", "ok", 0),
            json!({"state":"connected","sender":SENDER})
        );
        assert_eq!(
            f.call("check --pending --labels", "ok", 0)["channel_name"],
            "agent-room"
        );
        assert_eq!(
            f.call("check --pending", "switched", 1),
            hold("different_sender")
        );
        assert_eq!(
            f.call(&reconcile.replace(SENDER, "U1111111111"), "switched", 1),
            hold("different_sender")
        );
        let mut proof = json!({"transport":"slack","workspace":"T0000000000","target":"C0000000000",
            "external_id":stamp,"text":"HANDOFF_BODY"});
        let deliver = format!("bus deliver --id handoff --expect {}", f.digest);
        f.input(&deliver, proof.clone(), false);
        proof["sender_sha256"] = json!("0".repeat(64));
        f.input(&deliver, proof, false);
        assert_eq!(f.get("bus pending --id handoff"), pending);
        let stored = fs::read_to_string(
            f.root
                .path()
                .join(".spool/team")
                .join(&f.pool)
                .join("state.json"),
        )
        .unwrap();
        assert!(!stored.contains(SENDER) && !stored.contains("U1111111111"));
        for output in [
            f.get("bus status"),
            f.get("bus events"),
            f.get("team status"),
        ] {
            let text = output.to_string();
            assert!(
                !text.contains(SENDER)
                    && !text.contains("sender_sha256")
                    && !text.contains(pending["sender_sha256"].as_str().unwrap())
            );
        }
        assert_eq!(f.call(&reconcile, "ok", 0)["state"], "delivered");
        assert_eq!(f.get("bus status")["deliveries"][0]["state"], "delivered");
        assert_eq!(f.attempts(), 1);
    }

    /// The whole page was refused, with "Spool has no such message left to send".
    #[test]
    fn a_replay_says_which_answer_somebody_corrected() {
        let f = Fixture::simulated();
        f.call(&f.post(), "ok", 0);
        assert!(f.call("replies", "ok", 0).get("says").is_none());
        let taken = f.call("replies --replay", "CORRECTED", 0);
        assert_eq!(
            (&taken["imported"], &taken["corrected"]),
            (&json!(0), &json!(1))
        );
        let says = taken["says"].as_str().unwrap();
        assert!(says.contains("in your inbox again"), "{says}");
        let mail = f.get("team inbox --agent operator")["messages"][0].clone();
        assert_eq!(mail["text"], "CORRECTED");
        let source = mail["id"].as_str().unwrap();
        f.write(
            &format!("team send --from operator --to room --id next --reply-to {source}"),
            json!({"text":"FOLLOWUP_BODY"}),
        );
        let late = f.call("replies --replay", "CORRECTED twice", 0);
        assert_eq!(late["too_late"], json!([source]));
        assert!(
            late["says"].as_str().unwrap().contains("in Slack"),
            "{late}"
        );
        assert_eq!(f.get("team inbox --agent operator")["messages"][0], mail);
    }

    /// It said "Nobody could confirm it." after a check that had found nothing.
    #[test]
    fn the_check_and_the_post_name_the_sign_that_does_not_go_to_slack() {
        let f = Fixture::simulated();
        let send = |id: &str, text: &str| {
            let args = format!("team send --from operator --to room --id {id}");
            f.write(&args, json!({"text":text}));
            f.get(&format!("bus preview --id {id}"))
        };
        assert_eq!(send("lines", "One\r\nTwo")["text"], "One\nTwo");
        let digest = send("space", "Is it done\u{a0}?")["expect"].clone();
        let mut held = hold("hidden_sign");
        held["sign"] = json!("U+00A0 NO-BREAK SPACE");
        assert_eq!(f.call_for("space", "check", "ok", 1), held);
        let post = f.post().replace(&f.digest, digest.as_str().unwrap());
        assert_eq!(f.call_for("space", &post, "ok", 1), held);
        assert!(!f.root.path().join("runtime/methods").exists());
        f.unclaimed();
        for sign in [json!("U+00a0 PRIVATE"), json!("PRIVATE"), Value::Null] {
            let said = json!({"state":"hidden_sign","sign":sign});
            let mode = format!("held:{said}");
            assert_eq!(f.call("check", &mode, 1), hold("unavailable"));
        }
    }

    /// It said "Wait a minute", and after that it was never sent.
    #[test]
    fn a_post_that_slack_refused_can_go_out_later_and_one_without_an_answer_cannot() {
        let f = Fixture::simulated();
        assert_eq!(f.call(&f.post(), "Refused", 1), hold("rate_limited"));
        let status = f.get("bus status");
        assert_eq!(status["outbox"][0]["id"], "handoff", "{status}");
        f.unclaimed();
        assert_eq!(f.call(&f.post(), "Hold", 1), hold("service_unavailable"));
        assert_eq!(f.get("bus status")["deliveries"][0]["state"], "submitted");
        assert_eq!(f.call(&f.post(), "ok", 1), hold("local_hold"));
        assert_eq!(f.attempts(), 2);

        let f = Fixture::simulated();
        f.call(&f.post(), "Refused", 1);
        assert_eq!(f.call(&f.post(), "ok", 0)["state"], "delivered");
        let unclaim = format!("bus unclaim --id handoff --expect {}", f.digest);
        receipt(f.command(&unclaim), 2);
    }

    #[test]
    fn an_unbound_manual_claim_cannot_adopt_the_current_slack_sender() {
        let f = Fixture::simulated();
        let claim = format!("claim --id handoff --expect {}", f.digest);
        receipt(
            f.command(&format!("bus {claim} --sender-sha256 {}", "a".repeat(64))),
            2,
        );
        receipt(
            f.command(&format!(
                "bus --expect-pool {} {claim} --sender-sha256 {SENDER}",
                f.pool
            )),
            2,
        );
        f.unclaimed();
        f.get(&format!("bus {claim}"));
        let pending = f.get("bus pending --id handoff");
        assert!(pending.get("sender_sha256").is_none());
        let ts = format!("{}.001234", pending["submitted"]);
        assert_eq!(f.call("check --pending", "ok", 1), hold("sender_unbound"));
        assert_eq!(
            f.call(
                &format!(
                    "reconcile --sender {SENDER} --expect {} --timestamp {ts}",
                    f.digest
                ),
                "ok",
                1
            ),
            hold("sender_unbound")
        );
        assert!(!f.root.path().join("runtime/starts").exists());
        assert!(!f.root.path().join("runtime/methods").exists());
        assert_eq!(f.get("bus pending --id handoff"), pending);
    }

    #[test]
    fn two_competing_approvals_still_make_only_one_external_attempt() {
        let f = Fixture::simulated();
        fs::write(f.root.path().join("runtime/mode"), "ok").unwrap();
        let launch = || {
            f.slack(&f.post())
                .env(TOKEN, FAKE)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let children = [launch(), launch()];
        let mut states = children.map(|child| {
            let output = child.wait_with_output().unwrap();
            assert!(output.stderr.is_empty());
            let result: Value = serde_json::from_slice(&output.stdout).unwrap();
            result["state"].as_str().unwrap().to_owned()
        });
        states.sort();
        assert_eq!(states, ["delivered", "local_hold"]);
        assert_eq!(f.attempts(), 1);
    }

    #[test]
    fn held_echo_rolls_back_the_page_but_distinct_senders_and_prior_replay_are_safe() {
        let f = Fixture::simulated();
        let digest = f.followup();
        let post = format!("post --sender {SENDER} --expect {digest}");
        assert_eq!(f.call_for("next", &post, "lost", 1), hold("unavailable"));
        let initial = f.get("bus thread --id handoff");
        let before = f.get("team inbox --agent operator");
        for mode in ["batch", "author_missing"] {
            assert_eq!(f.call("replies", mode, 1), reconcile_required("next"));
            assert_eq!(f.get("bus thread --id handoff"), initial);
            assert_eq!(f.get("team inbox --agent operator"), before);
        }
        // Same sender and text but a Slack timestamp before the specific
        // inbound question. A replay may safely fill this historical gap.
        assert_eq!(f.call("replies --replay", "older", 0)["imported"], 1);
        assert_eq!(f.get("bus thread --id handoff"), initial);
        let other = f.call("replies", "other", 0);
        assert_eq!(other["imported"], 1);
        assert_eq!(f.call("replies", "ok", 1), reconcile_required("next"));
        assert_eq!(f.get("bus thread --id handoff")["after"], other["after"]);
        let stamp = fs::read_to_string(f.root.path().join("runtime/outgoing")).unwrap();
        let reconcile =
            format!("reconcile --sender {SENDER} --expect {digest} --timestamp {stamp}");
        assert_eq!(
            f.call_for(
                "next",
                &reconcile.replace(SENDER, "U1111111111"),
                "switched",
                1
            ),
            hold("different_sender")
        );
        assert_eq!(
            f.call_for("next", &reconcile, "changed_author", 1),
            hold("invalid_receipt")
        );
        assert_eq!(
            f.call_for("next", &reconcile, "ok", 0)["state"],
            "delivered"
        );
        assert_eq!(f.call("replies", "changed_author", 1), hold("local_hold"));
        let done = f.call("replies", "ok", 0);
        assert_eq!(done["imported"], 0);
        assert_eq!(done["after"], stamp);
        assert_eq!(f.get("team inbox --agent operator")["total"], 3);
        assert_eq!(f.attempts(), 2);
    }

    #[test]
    fn unresolved_manual_sender_does_not_hide_a_confirmed_echo_on_replay() {
        let f = Fixture::simulated();
        let digest = f.followup();
        let post = format!("post --sender {SENDER} --expect {digest}");
        f.call_for("next", &post, "ok", 0);
        let prior = f.get("bus thread --id handoff");
        let mail = f.get("team inbox --agent operator");
        let incoming = mail["messages"][0]["id"].as_str().unwrap();
        // The unbound claim sorts before the confirmed reply. Its matching
        // text cannot override the latter's exact service ID.
        f.write(
            &format!("team send --from operator --to room --id another --reply-to {incoming}"),
            json!({"text":"FOLLOWUP_BODY"}),
        );
        let review = f.get("bus preview --id another");
        f.get(&format!(
            "bus claim --id another --expect {}",
            review["expect"].as_str().unwrap()
        ));
        assert_eq!(f.call("replies", "ok", 0)["imported"], 0);
        let saved = f.get("bus thread --id handoff");
        assert_ne!(prior["after"], saved["after"]);
        let replay = format!("replies --after {}", prior["after"].as_str().unwrap());
        assert_eq!(f.call(&replay, "ok", 0)["imported"], 0);
        // We cannot infer the author of the unbound attempt. A new service
        // ID at or after the claim remains ambiguous even with a known author.
        let pending = f.get("bus pending --id another");
        let other = format!("other:{}", pending["submitted"].as_u64().unwrap());
        assert_eq!(f.call(&replay, &other, 1), reconcile_required("another"));
        assert_eq!(f.get("bus thread --id handoff"), saved);
        assert_eq!(
            f.get("team inbox --agent operator")["messages"],
            mail["messages"]
        );
        assert_eq!(f.attempts(), 2);
    }

    #[test]
    fn outbound_reply_is_reviewed_separately_and_its_echo_is_not_inbound_mail() {
        for interrupted in [false, true] {
            let f = Fixture::simulated();
            f.call(&f.post(), "ok", 0);
            let scan = f.call("replies", "ok", 0);
            let inbound = f.get("team inbox --agent operator");
            let incoming = inbound["messages"][0]["id"].as_str().unwrap();
            f.write(
                &format!("team send --from operator --to room --id next --reply-to {incoming}"),
                json!({"text":"FOLLOWUP_BODY"}),
            );
            let preview = f.get("bus preview --id next");
            let digest = preview["expect"].as_str().unwrap();
            assert_eq!(
                preview["thread"],
                fs::read_to_string(f.root.path().join("runtime/submitted")).unwrap()
            );
            assert_eq!(
                f.call_for("next", &f.post(), "ok", 1),
                hold("preview_changed")
            );
            let action = format!("post --sender {SENDER} --expect {digest}");
            assert_eq!(scan["imported"], 1);
            let delivered = if interrupted {
                assert_eq!(f.call_for("next", &action, "lost", 1), hold("unavailable"));
                assert_eq!(f.call_for("next", &action, "ok", 1), hold("local_hold"));
                assert_eq!(f.call("replies", "ok", 1), reconcile_required("next"));
                assert_eq!(
                    f.get("team inbox --agent operator")["messages"],
                    inbound["messages"]
                );
                let ts = fs::read_to_string(f.root.path().join("runtime/outgoing")).unwrap();
                let reconcile =
                    format!("reconcile --sender {SENDER} --expect {digest} --timestamp {ts}");
                f.call_for("next", &reconcile, "ok", 0)
            } else {
                f.call_for("next", &action, "ok", 0)
            };
            assert_eq!(
                delivered,
                json!({"version":1,"pool_sha256":f.pool,"id":"next","state":"delivered"})
            );
            let echo = f.call("replies", "ok", 0);
            assert_eq!(echo["matched"], 1);
            assert_eq!(echo["imported"], 0);
            assert_eq!(
                echo["after"],
                fs::read_to_string(f.root.path().join("runtime/outgoing")).unwrap()
            );
            assert_eq!(
                f.get("team inbox --agent operator")["messages"],
                inbound["messages"]
            );
            assert_eq!(f.attempts(), 2);
        }
    }

    #[test]
    fn a_reply_receipt_requires_the_position_saved_in_the_local_ledger() {
        let f = Fixture::simulated();
        f.call(&f.post(), "ok", 0);
        let initial = f.get("bus thread --id handoff");
        assert_eq!(f.call("replies", "uncommitted", 1), hold("unavailable"));
        assert_eq!(f.get("bus thread --id handoff"), initial);
        let scan = f.call("replies", "ok", 0);
        assert_eq!(scan["imported"], 1);
        assert_eq!(f.get("bus thread --id handoff")["after"], scan["after"]);
    }

    #[test]
    fn an_empty_reply_scan_cannot_discard_the_saved_cursor() {
        let f = Fixture::simulated();
        f.call(&f.post(), "ok", 0);
        let scan = f.call("replies", "ok", 0);
        assert_eq!(f.call("replies", "fake_checked", 1), hold("unavailable"));
        assert_eq!(f.get("bus thread --id handoff")["after"], scan["after"]);
    }

    #[test]
    fn an_empty_reply_replay_preserves_the_saved_cursor() {
        let f = Fixture::simulated();
        f.call(&f.post(), "ok", 0);
        let scan = f.call("replies", "ok", 0);
        assert_eq!(
            f.call("replies --replay", "fake_checked", 0),
            json!({"state":"checked","matched":0,"imported":0,"replay":true,"more":false,"after":null})
        );
        assert_eq!(f.get("bus thread --id handoff")["after"], scan["after"]);
    }

    #[test]
    fn a_claimed_message_is_held_without_starting_the_adapter_again() {
        for (mode, code) in [("ok", 0), ("lost", 1)] {
            let f = Fixture::simulated();
            f.call(&f.post(), mode, code);
            for _ in 0..3 {
                assert_eq!(f.call(&f.post(), "ok", 1), hold("local_hold"));
            }
            let starts = fs::read_to_string(f.root.path().join("runtime/starts")).unwrap();
            assert_eq!(starts.lines().count(), 1);
            assert_eq!(f.attempts(), 1);
        }
    }

    #[test]
    fn a_claimed_message_is_not_checked_again_by_starting_the_adapter() {
        for (mode, code) in [("ok", 0), ("lost", 1)] {
            let f = Fixture::simulated();
            assert_eq!(f.call("check", "ok", 0)["state"], "connected");
            f.call(&f.post(), mode, code);
            let count = |name: &str| {
                fs::read_to_string(f.root.path().join("runtime").join(name))
                    .unwrap()
                    .lines()
                    .count()
            };
            let methods = count("methods");
            for action in ["check", "check", "check --labels"] {
                assert_eq!(f.call(action, "ok", 1), hold("local_hold"));
            }
            assert_eq!(count("starts"), 2);
            assert_eq!(count("methods"), methods);
            // An unresolved attempt can still be checked for its sender.
            if mode == "lost" {
                assert_eq!(f.call("check --pending", "ok", 0)["state"], "connected");
                assert_eq!(count("starts"), 3);
            }
            assert_eq!(f.attempts(), 1);
        }
    }

    #[test]
    fn a_pending_check_requires_an_unresolved_attempt_without_starting_the_adapter() {
        let f = Fixture::simulated();
        assert_eq!(f.call("check --pending", "ok", 1), hold("local_hold"));
        assert!(!f.root.path().join("runtime/starts").exists());
        assert_eq!(f.call(&f.post(), "ok", 0)["state"], "delivered");
        let starts = fs::read_to_string(f.root.path().join("runtime/starts"))
            .unwrap()
            .lines()
            .count();
        assert_eq!(starts, 1);
        assert_eq!(f.call("check --pending", "ok", 1), hold("local_hold"));
        assert_eq!(
            fs::read_to_string(f.root.path().join("runtime/starts"))
                .unwrap()
                .lines()
                .count(),
            starts
        );
        assert_eq!(f.attempts(), 1);
    }

    #[test]
    fn a_recorded_post_is_delivered_even_when_the_adapter_stops_early() {
        let f = Fixture::simulated();
        assert_eq!(
            f.call(&f.post(), "stopped", 0),
            json!({"version":1,"pool_sha256":f.pool,"id":"handoff","state":"delivered"})
        );
        assert_eq!(f.get("bus status")["deliveries"][0]["state"], "delivered");
        assert_eq!(f.call(&f.post(), "ok", 1), hold("local_hold"));
        assert_eq!(f.attempts(), 1);
    }

    #[test]
    fn a_confirmed_reconcile_is_held_without_starting_the_adapter() {
        let f = Fixture::simulated();
        assert_eq!(f.call(&f.post(), "lost", 1), hold("unavailable"));
        let stamp = fs::read_to_string(f.root.path().join("runtime/submitted")).unwrap();
        let reconcile = format!(
            "reconcile --sender {SENDER} --expect {} --timestamp {stamp}",
            f.digest
        );
        assert_eq!(f.call(&reconcile, "ok", 0)["state"], "delivered");
        let count = || {
            fs::read_to_string(f.root.path().join("runtime/starts"))
                .unwrap()
                .lines()
                .count()
        };
        let starts = count();
        assert_eq!(f.call(&reconcile, "ok", 1), hold("local_hold"));
        assert_eq!(count(), starts);
        assert_eq!(f.attempts(), 1);
    }

    #[test]
    fn a_confirmed_delivery_holds_reconcile_and_pending_check_before_slack_authorization() {
        let f = Fixture::simulated();
        assert_eq!(f.call(&f.post(), "ok", 0)["state"], "delivered");
        let stamp = fs::read_to_string(f.root.path().join("runtime/submitted")).unwrap();
        let reconcile = format!(
            "reconcile --sender {SENDER} --expect {} --timestamp {stamp}",
            f.digest
        );
        assert_eq!(receipt(f.slack(&reconcile), 1), hold("local_hold"));
        assert_eq!(receipt(f.slack("check --pending"), 1), hold("local_hold"));
        assert_eq!(receipt(f.slack("replies"), 1), hold("missing_oauth"));
    }

    #[test]
    fn a_mismatched_reconcile_digest_reports_preview_change_before_slack_authorization() {
        let f = Fixture::simulated();
        assert_eq!(f.call(&f.post(), "lost", 1), hold("unavailable"));
        let stamp = fs::read_to_string(f.root.path().join("runtime/submitted")).unwrap();
        let wrong = format!(
            "reconcile --sender {SENDER} --expect {} --timestamp {stamp}",
            "0".repeat(64)
        );
        assert_eq!(receipt(f.slack(&wrong), 1), hold("preview_changed"));
        let right = format!(
            "reconcile --sender {SENDER} --expect {} --timestamp {stamp}",
            f.digest
        );
        assert_eq!(receipt(f.slack(&right), 1), hold("missing_oauth"));
    }

    #[test]
    fn a_wrong_reconcile_digest_is_held_without_starting_the_adapter() {
        let f = Fixture::simulated();
        assert_eq!(f.call(&f.post(), "lost", 1), hold("unavailable"));
        let stamp = fs::read_to_string(f.root.path().join("runtime/submitted")).unwrap();
        let count = || {
            fs::read_to_string(f.root.path().join("runtime/starts"))
                .unwrap()
                .lines()
                .count()
        };
        let starts = count();
        let wrong = format!(
            "reconcile --sender {SENDER} --expect {} --timestamp {stamp}",
            "0".repeat(64)
        );
        assert_eq!(f.call(&wrong, "ok", 1), hold("preview_changed"));
        assert_eq!(count(), starts);
        assert_eq!(f.get("bus status")["deliveries"][0]["state"], "submitted");
        assert_eq!(f.attempts(), 1);
    }

    #[test]
    fn an_impossible_reconcile_timestamp_reports_before_slack_authorization() {
        let f = Fixture::simulated();
        assert_eq!(f.call(&f.post(), "lost", 1), hold("unavailable"));
        let early = format!(
            "reconcile --sender {SENDER} --expect {} --timestamp 1700000000.000100",
            f.digest
        );
        assert_eq!(receipt(f.slack(&early), 1), hold("invalid_receipt"));
    }

    #[test]
    fn a_reconcile_timestamp_before_the_attempt_does_not_start_the_adapter() {
        let f = Fixture::simulated();
        assert_eq!(f.call(&f.post(), "lost", 1), hold("unavailable"));
        let count = || {
            fs::read_to_string(f.root.path().join("runtime/starts"))
                .unwrap()
                .lines()
                .count()
        };
        let starts = count();
        let early = format!(
            "reconcile --sender {SENDER} --expect {} --timestamp 1700000000.000100",
            f.digest
        );
        assert_eq!(f.call(&early, "ok", 1), hold("invalid_receipt"));
        assert_eq!(count(), starts);
        assert_eq!(f.get("bus status")["deliveries"][0]["state"], "submitted");
        assert_eq!(f.attempts(), 1);
    }

    #[test]
    fn a_recorded_reconcile_is_delivered_even_when_the_adapter_stops_early() {
        let f = Fixture::simulated();
        assert_eq!(f.call(&f.post(), "lost", 1), hold("unavailable"));
        let stamp = fs::read_to_string(f.root.path().join("runtime/submitted")).unwrap();
        let reconcile = format!(
            "reconcile --sender {SENDER} --expect {} --timestamp {stamp}",
            f.digest
        );
        assert_eq!(
            f.call(&reconcile, "stopped", 0),
            json!({"version":1,"pool_sha256":f.pool,"id":"handoff","state":"delivered"})
        );
        assert_eq!(f.get("bus status")["deliveries"][0]["state"], "delivered");
        assert_eq!(f.call(&reconcile, "stopped", 1), hold("local_hold"));
        assert_eq!(f.attempts(), 1);
    }

    #[test]
    fn a_recorded_delivery_outranks_an_unavailable_adapter_report() {
        for reconciled in [false, true] {
            let f = Fixture::simulated();
            let action = if reconciled {
                assert_eq!(f.call(&f.post(), "lost", 1), hold("unavailable"));
                let stamp = fs::read_to_string(f.root.path().join("runtime/submitted")).unwrap();
                format!(
                    "reconcile --sender {SENDER} --expect {} --timestamp {stamp}",
                    f.digest
                )
            } else {
                f.post()
            };
            assert_eq!(
                f.call(&action, "withheld", 0),
                json!({"version":1,"pool_sha256":f.pool,"id":"handoff","state":"delivered"})
            );
            assert_eq!(f.get("bus status")["deliveries"][0]["state"], "delivered");
            assert_eq!(f.attempts(), 1);
        }
    }

    #[test]
    fn a_reconcile_without_an_attempt_is_held_without_starting_the_adapter() {
        let f = Fixture::simulated();
        let reconcile = format!(
            "reconcile --sender {SENDER} --expect {} --timestamp 1800000000.000100",
            f.digest
        );
        assert_eq!(f.call(&reconcile, "ok", 1), hold("local_hold"));
        assert!(!f.root.path().join("runtime/starts").exists());
        f.unclaimed();
    }

    #[test]
    fn a_reconcile_without_team_state_is_held_without_starting_the_adapter() {
        let f = Fixture::simulated();
        fs::remove_dir_all(f.root.path().join(".spool/team")).unwrap();
        let reconcile = format!(
            "reconcile --sender {SENDER} --expect {} --timestamp 1800000000.000100",
            f.digest
        );
        assert_eq!(f.call(&reconcile, "ok", 1), hold("local_hold"));
        assert!(!f.root.path().join("runtime/starts").exists());
    }

    #[test]
    fn symlinked_local_state_is_an_invalid_path() {
        let f = Fixture::simulated();
        let away = f.root.path().join("state-away");
        fs::rename(f.root.path().join(".spool"), &away).unwrap();
        symlink(&away, f.root.path().join(".spool")).unwrap();
        assert_eq!(f.call(&f.post(), "ok", 1), hold("invalid_paths"));
        assert!(!f.root.path().join("runtime/starts").exists());
    }

    #[test]
    fn a_token_in_a_slack_label_is_never_forwarded() {
        let f = Fixture::simulated();
        assert_eq!(
            f.call("check --labels", "token_label", 1),
            hold("unavailable")
        );
        f.unclaimed();
    }

    /// A person then reads what to do about it, instead of "Nobody could confirm it."
    #[test]
    fn a_wrong_clock_a_limit_and_a_missing_right_say_what_they_are() {
        let f = Fixture::simulated();
        for (state, more) in [
            (
                "clock_mismatch",
                json!({"service_time_skew_seconds":-60,"next":"sync_clock"}),
            ),
            (
                "clock_mismatch",
                json!({"cause":"missing_service_time","next":"retry"}),
            ),
            ("rate_limited", json!({"retry_after_seconds":30})),
            ("missing_scope", json!({"next":"reconcile"})),
        ] {
            let mut said = more;
            said["state"] = json!(state);
            assert_eq!(f.call("check", &format!("held:{said}"), 1), hold(state));
        }
        // What nobody knows still stays inside.
        let said = json!({"state":"rate_limited","extra":FAKE});
        assert_eq!(
            f.call("check", &format!("held:{said}"), 1),
            hold("unavailable")
        );
    }

    #[test]
    fn arbitrary_output_and_nonadvancing_cursors_are_never_forwarded() {
        let f = Fixture::simulated();
        for m in ["unknown", "malformed", "large"] {
            assert_eq!(f.call("check", m, 1), hold("unavailable"));
        }
        assert_eq!(f.call(&f.post(), "fake_delivered", 1), hold("unavailable"));
        f.unclaimed();
        assert_eq!(f.call(&f.post(), "ok", 0)["state"], "delivered");
        assert_eq!(f.call("replies", "fabricated", 1), hold("unavailable"));
        assert_eq!(
            f.call("replies --after 1800000000.000003", "stale", 1),
            hold("unavailable")
        );
    }

    #[test]
    fn a_forged_delivery_receipt_for_an_already_delivered_reconcile_is_rejected() {
        let f = Fixture::simulated();
        assert_eq!(f.call(&f.post(), "ok", 0)["state"], "delivered");
        let stamp = fs::read_to_string(f.root.path().join("runtime/submitted")).unwrap();
        let reconcile = format!(
            "reconcile --sender {SENDER} --expect {} --timestamp {stamp}",
            f.digest
        );
        assert_eq!(f.call(&reconcile, "fake_delivered", 1), hold("local_hold"));
        assert_eq!(f.attempts(), 1);
    }

    #[test]
    fn a_reply_receipt_requires_a_delivered_thread_in_the_local_ledger() {
        let f = Fixture::simulated();
        assert_eq!(f.call("replies", "fake_checked", 1), hold("local_hold"));
        assert_eq!(
            f.call("replies --replay", "fake_checked", 1),
            hold("local_hold")
        );
        assert!(!f.root.path().join("runtime/starts").exists());
        f.unclaimed();
    }

    #[test]
    fn an_unpreviewable_or_mismatched_post_holds_without_starting_the_adapter() {
        let f = Fixture::simulated();
        assert_eq!(f.call_for("missing", "check", "ok", 1), hold("local_hold"));
        assert_eq!(
            f.call_for("missing", &f.post(), "ok", 1),
            hold("local_hold")
        );
        assert_eq!(
            f.call(&f.post().replace(&f.digest, &"0".repeat(64)), "ok", 1),
            hold("preview_changed")
        );
        assert!(!f.root.path().join("runtime/starts").exists());
        f.unclaimed();
    }

    #[test]
    fn an_unresolved_post_is_not_scanned_for_replies_by_starting_the_adapter() {
        let f = Fixture::simulated();
        assert_eq!(f.call(&f.post(), "lost", 1), hold("unavailable"));
        let starts = fs::read_to_string(f.root.path().join("runtime/starts")).unwrap();
        assert_eq!(f.call("replies", "ok", 1), hold("local_hold"));
        assert_eq!(
            fs::read_to_string(f.root.path().join("runtime/starts")).unwrap(),
            starts
        );
    }

    #[test]
    fn a_delivered_reply_is_not_scanned_for_replies_by_starting_the_adapter() {
        let f = Fixture::simulated();
        let digest = f.followup();
        let post = format!("post --sender {SENDER} --expect {digest}");
        assert_eq!(f.call_for("next", &post, "ok", 0)["state"], "delivered");
        let starts = fs::read_to_string(f.root.path().join("runtime/starts")).unwrap();
        assert_eq!(f.call_for("next", "replies", "ok", 1), hold("local_hold"));
        assert_eq!(
            f.call_for("next", "replies --replay", "ok", 1),
            hold("local_hold")
        );
        assert_eq!(
            fs::read_to_string(f.root.path().join("runtime/starts")).unwrap(),
            starts
        );
    }

    #[test]
    fn a_delivered_reply_holds_replies_before_slack_authorization() {
        let f = Fixture::simulated();
        let digest = f.followup();
        let post = format!("post --sender {SENDER} --expect {digest}");
        assert_eq!(f.call_for("next", &post, "ok", 0)["state"], "delivered");
        assert_eq!(
            receipt(f.slack_for("next", "replies"), 1),
            hold("local_hold")
        );
        assert_eq!(
            receipt(f.slack_for("next", "replies --replay"), 1),
            hold("local_hold")
        );
        assert_eq!(receipt(f.slack("replies"), 1), hold("missing_oauth"));
    }

    #[test]
    fn an_overlong_post_is_held_without_starting_the_adapter() {
        let f = Fixture::simulated();
        f.write(
            "team send --from operator --to room --id long",
            json!({"text": "x".repeat(4001)}),
        );
        let digest = f.get("bus preview --id long")["expect"]
            .as_str()
            .unwrap()
            .to_owned();
        let post = format!("post --sender {SENDER} --expect {digest}");
        assert_eq!(
            receipt(f.slack_for("long", &post), 1),
            hold("message_too_long")
        );
        for _ in 0..3 {
            assert_eq!(f.call_for("long", &post, "ok", 1), hold("message_too_long"));
        }
        assert!(!f.root.path().join("runtime/starts").exists());
        assert!(!f.root.path().join("runtime/methods").exists());
        f.unclaimed();
    }
}
