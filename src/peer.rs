//! Provision one fixed, public adapter over an existing trusted SSH route.
//! The peer never receives pool data, provider settings or sign-in material.
pub(crate) mod checkpoint;
mod common;

use crate::{
    fleet,
    spec::{Pool, digest, hash, ssh_alias},
    upkeep,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

const SETUP: &str = include_str!("../adapters/peer_setup.py");
const WORKER: &[u8] = include_bytes!("../adapters/worker.py");
const FENCE: &[u8] = include_bytes!("../adapters/fence.py");
const PATH: &str = "spool-home/worker.py";

/// What can be wrong with a path there, in a word that a script can compare, and what helps.
const REPAIRS: [(&str, &str); 6] = [
    (
        "others_can_write",
        "Others can write to {path}. Run there: chmod go-w {path}",
    ),
    (
        "not_yours",
        "{path} belongs to another account. Run there: sudo chown \"$(id -un)\" {path}",
    ),
    (
        "no_access",
        "This account cannot read and write {path}. Run there: chmod u+rwx {path}",
    ),
    (
        "link",
        "{path} is a link or behind one, and Spool follows none. What it leads to has to be in \
         its place. To see that, run there: readlink -f {path}",
    ),
    (
        "full",
        "The disk of that computer is full. To see how much is free, run there: df -h ~",
    ),
    (
        "other",
        "Spool cannot use {path} as it is. To look at it, run there: ls -la {path}",
    ),
];

// Only versions published in this repository are eligible for replacement.
// release/publish.py adds the worker and the fence of each release, so a change
// to one of them leaves these lists alone.
// Locally modified, unrecognized and custom-path adapters remain untouched.
const PREVIOUS: &[&str] = &[
    "fa45abd53616ce6e611377413c2bf2016cc61c50509a9c838c4ceb0834805f4e", // v0.1.61
    "3597c19dcaed6af5b1d7dc16405b1b9ae32c19af2975ecc12a8735226193d21b", // v0.1.60
    "9456878c7ac254eb15fa4eebddf55181d89538abbacf0b4ea5417d453ef9e479", // v0.1.55
    "afc92b82b24c2f080a410eae330557912629bb62b8d2ba4eea564db01d5de430", // v0.1.27
    "4f1bff6c8eb6df0585de24f611dfdbad314dede43ebd655dcff3f10a89e45d93", // v0.1.25
    "819121dbd8925bbc119333312f2058da5a64c2197b3aa4254fcc15ebea3f2fcc", // v0.1.24
    "fed6a6230f4e2766ea1a5fddcbaba7de47e4fd92dcb3310d30cc168f1079a10f", // v0.1.23
    "aa7e5b4dc4ed9997389893d3eb531cb9437ed10caf88b4be89068fe2f16a3c86", // v0.1.19
    "82b66e6bd0de935658311b7e05c35e3d270c684263c7fbca4d274bfca52eb1bc", // v0.1.18
    "0a8262e0fcc918f995ae1bff61401dddaf501e48f1175ccf2a078d643e192bf6", // v0.1.17
    "864dfadcbb51524f10caa19dfbff1501072679f93ab239632cf03a6c4765c121", // v0.1.16
    "da949e3f390c3c531eb046723d63e4bafd5e2279de2268a434916f8e658da3db", // v0.1.15
    "18ce5b5538cc45b87c2d61562f26b23244c298c3c2ec4f7add219753e5a8fcb5", // v0.1.14
    "8952d7f5fd6f06ef1abab308e2c33b3d1a2817ba6a1adeb91afa3887cdc6f5ff", // v0.1.13
    "e3c128aae9b66c7e99252ad1115ac2038b84334cbee1355fcfa48ec1d197bf63", // v0.1.12
    "c1b4bc46d040a6cc91a49b313184193b9cf99e9dfef8abb4df08df32ca012df8", // 59abb8f
    "2c9bd2f37a72238133a164f4e605d3c19985517c3d1bc6a51e419023b8de0fe8", // 24c98b5b
    "d8d0638685d5130001c2c0050323e4a9600b339c72c0bcb139b0188d4efff9c2", // a7725b2
    "902526892298dcf50da6e9e1e811bc88a6c5610ff511778eed5624e088dd9db8", // b31a620
    "30008043e7c252302ffd47e08e77fd3b9fb93b1090749821905a7b26f990d4c2", // 04c76f6
    "550d050db29520da9b6189e6a23fdba740cb76300c4c40edd926d3cd8ac612be", // e070d07
    "0da45a439cd0abdd16cee780a1856d928f59ba7e2e6641cf2148c96cb4dda068", // 3b4cb0e
    "2b40295ccadddcc36062fd748c5dd866c81173c0ba324187a6b53bfee4efb499", // cbf141f
    "b6a4776a140680182a538449bfa24a250cb702ea8220c8f9b150e5fc2a54d69c", // 3284435
    "93c7e87a5b82f5a322c47ad7d51392c40c0ec5d47a1041e299f9574ccc18fdcc", // 5a1e426
    "c2c79246bb39bc136c34a01e2837407f868b6d97c0431b2572c1f2880b752731", // 1139665
    "3f211dca7201e8fe42bebc7152f72fa3d0873895d30f790c8ae6088af5538b57", // d5d97a9
    "7c62b899ad6ebd5528fd77713410e6a8241234bb06d0eda7d96b843cb894d0ba", // 32baf95
    "82466b9262d96fae16d695bb69bbf1574ce62548f72b008c7d6ec649bc3eceb3", // f3098ea
    "ea2e1986bb1d5d8e6aee934a0789c58907e450d60cda76ddb451683f838ac62a", // 72d9d46
    "02ccf7d074d30d507ed1c791ec3f3a33ea6960aa7d6abe56e396ab2f081b8fa2", // e4736d2
    "bddf559cf7d61f18a6773686cb12fa23e0e1f9485a3df00467152c61eb10b683", // 424e99f
    "65bc548663686636c35edfd7df6a59be2b8013b53a1f2287a1a5a048105d17f0", // 348d64c
    "02e439492c027dff176875d91c2c256331448040e16b9b442186dd1527a6afb9", // ea766dd
    "d49a07a2544070e43a288344e5ce80e7d72990cb1e215507eb06c46169438848", // 9a9cd9a
    "2bb504f9be96164ae418bff998256d2e7b4f2d4011d351ce08f242e51c621c04", // 295c417
    "aca10d155708ec21b9ced6dcb9424bf8bd64e14c07006c41b4246cff456fd6f0", // a469b2c
    "acdb7b91ddf5d4f64417f2d62aaf7c98fc39d04deabe6a03a397073bd83ab992", // fb14e2d
    "830339fae63572a73078d71f07eb3350b2bacbb6001abd742a89676c1fa1898e", // b0649ee
    "b8e11caedd611f131003d2da7e70dc707d0a04bcb23020d8d175a303968aa6fd", // 3da5769
    "173413dc62fe29b30be9d417d3e0b3b647d0864c358997bfb81696fd646cbf3f", // f8257d3
    "34b9f03f7a0ef70d2219ba367e5678a42f8fc2627a4a17289edf3ec635862d08", // 2650730
    "c01fb1a94c6be2a8addc63ac1f3b3a3236759d85f17aaad25b6c992afb851fdc", // 12ce0bc
    "92a0f7be0e4d23d144cf6257190ef28e300c4d0b92319927a8f975a7b981d7a6", // 87122ce
    "0feee852fddb1cea36ae13c91d2041bb58cad6727557033104804e1293f69865", // 112c91d
    "a1995f9cdcf3c5f3ad8ae5efdbdb7c9ce75af5d93b0f59efcfc8b68cc45479e2", // 58384b1
    "32ceaaf914bf01d1cb7d42bb5b5a66c64d296a4bf1309d0dbef6c3618882bc8f", // 234d193
    "fc76dff657121d5d69eef4596278ebeaafb4ce29a056d32438a0aab1c734a3fa", // 53dd2b5
    "6efc59be06a5f51fe49025dd568c6a4eb8635277d59ce7c9ea239b3cda72993c", // adb381e
    "39951f60a1f1d15b10e0ae0751ceff81b460e08562b4f0c609a10a32a193cb55", // aa00c5b
    "fab0ea1bf6eaef9331397601ee958b574b4e4c0d9e97132ff186ddca75923a29", // 30badbc
    "ad758254d1ee1b1ea16a26cd922e1cab2905345061d19887c246a53bc49218bb", // 3efe6aa
    "04607076f5aa138870cbe461f2c0ad2f78ad217fc2106a0d605ade2e10fcca1c", // 31e1f5a
    "7e89f2089031ab4bd42ca0bf12791e165b4312787bd11616052a1b3381f25cfc", // 3a53a61
    "c42509802f85c55fe8a4182962a46dc4cb1e6bb2275dbbb04b370b53ea85bd51", // 545ecea
    "f85b8ba6e37d1e64030de42d9872c9ec6216356ddc6092ff30406807cfe349ad", // b43c9ad
    "5775a538e8b69957ce78f99879f09a3ab77e69a938862cbf031c92c13979bfeb", // bfa4bcd
    "66447bfefb6cdf1b017e2b7fe1cd9c5d4a13ae456624b4f51ae8b0240dc985bf", // 0730387
    "2740a738b18a5dc0e7b0f988581e2274d9ce91ba39e08ab17982133974a78861", // 0b5f981
];

/// The same for adapters/fence.py, which goes with the worker.
const PREVIOUS_FENCES: &[&str] = &[
    "327fd997450d53563f657019f5f6eeda86c0f9b69a8c5984b9139885f511abcf", // v0.1.60
    "6962f9a82d15a99192b912b4293d21555475634931b6850fcad1f1cd031cbd68", // v0.1.25
    "7532944fe5995e5e3346c951b5ed9940c89d32f433ab2d051cf1e0475f18b548", // v0.1.24
    "85070cc4133ea65c57405c601173446aa28fd7efcee94f48bcd8cec9946363d7", // v0.1.19
    "16d79a3eaaa3b4760edd58aa1021fa3a1487aa7a1b48c1338c648224e8c7bc30", // v0.1.17
    "65d6e3af9d21ca88d4f07e7fa7b7467fc9970d923e3ab455e6bfdbac79a934c4", // v0.1.12
    "5606660c0abab36b9cff7809a5aeecc4364d75e5e274f3c3719308b4213ef5c6", // bbfd027
    "8e13f3449c7e1e80a19779500f33c2df623efdded34407cddd64088495e2d497", // 2e2b001
    "3a792ba469142395abecf118ca4db5b4d2abf0116a6d282209520d1d08538c09", // 000b0cc
    "af41f943e8f2c56874fe65aef954708991f655f6f3207623c731dd850d99ea0f", // 32baf95
    "440053795536ecf812541c326046bcc209562648356004e7ea129fbcf5760ce5", // 8b8eb99
    "0023b026f0cdcebac71e3624facdb93662d10256e44b0daf8d8b09eaead9dde1", // fdcbb13
    "5d6fb91873c2473d992f4e502df83a054dda43a1ee24605816852035a8d72ee7", // a412920
    "dafbad15bcdcc846a9036f8a7758da4dbc9cdd9b4425ba93f1a4f1a0aebd438f", // 7264cca
    "3654828912b245d64b9e9aa6746122d981867d78979286e9edd7d3e822d62a23", // 295c417
];

#[derive(clap::Args, Default)]
pub struct Options {
    /// One enabled SSH alias of the pool. Alone, it shows what the pool says about that
    /// computer and connects to nothing.
    #[arg(
        long,
        default_value = "",
        hide_default_value = true,
        required_unless_present = "checkpoint"
    )]
    host: String,
    /// Inspect the standard worker on the peer without running it.
    #[arg(long, conflicts_with = "install")]
    check: bool,
    /// Install or update only the exact standard adapter just reviewed.
    #[arg(long, requires = "expect", group = "change")]
    install: bool,
    /// The review_sha256 from --check on this peer. With --restore, the sha256 of a checkpoint
    /// that is newer than it looks, because a clock was set.
    #[arg(long, requires = "change", conflicts_with = "check")]
    expect: Option<String>,
    /// Refuse a changed pool before connecting.
    #[arg(long)]
    expect_pool: Option<String>,
    /// Write the allowlisted queue checkpoint for a standby. Offline.
    #[arg(
        long,
        conflicts_with_all = ["host", "check", "install", "expect_pool"]
    )]
    checkpoint: bool,
    /// Parse a checkpoint file and reject unknown versions or fields.
    #[arg(long, requires = "checkpoint", conflicts_with = "restore")]
    read_checkpoint: Option<PathBuf>,
    /// Go on with the jobs of a checkpoint file here, or take back what another computer did.
    #[arg(long, requires = "checkpoint", value_name = "FILE", group = "change")]
    restore: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u8,
    status: String,
    installed_sha256: Option<String>,
    backup_sha256: Option<String>,
    /// With `unsafe`, one word for what is wrong, and the path.
    #[serde(default)]
    why: Option<String>,
    #[serde(default)]
    at: Option<String>,
}

impl Receipt {
    /// What is wrong, and what helps. Only words and paths that are known here are passed on.
    fn repair(&self) -> (&'static str, String) {
        let known = ["~", "~/spool-home/worker.py", "~/spool-home/fence.py"];
        let at = known.iter().find(|at| self.at.as_deref() == Some(at));
        let row = REPAIRS
            .iter()
            .find(|(why, _)| self.why.as_deref() == Some(why));
        let (why, help) = row.unwrap_or(&REPAIRS[5]);
        (why, help.replace("{path}", at.unwrap_or(&"~/spool-home")))
    }
}

#[derive(Serialize)]
struct Report<'a> {
    version: u8,
    pool_sha256: String,
    host: &'a str,
    worker_sha256: String,
    workers: Vec<&'a str>,
    status: &'static str,
    installed_sha256: Option<String>,
    review_sha256: Option<String>,
    backup_sha256: Option<String>,
    /// Why the status is `unsafe`, and the command that helps.
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    help: Option<String>,
}

/// Whether this repository once had a worker with this digest.
pub(crate) fn published(digest: &str) -> bool {
    PREVIOUS.contains(&digest)
}

fn valid(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn standard(args: &[String]) -> bool {
    let [python, isolated, rest @ ..] = args else {
        return false;
    };
    let rest = if rest.first().is_some_and(|s| s == "-S") {
        &rest[1..]
    } else {
        rest
    };
    let [path, provider, ..] = rest else {
        return false;
    };
    python == "python3"
        && isolated == "-I"
        && path == PATH
        && matches!(
            provider.as_str(),
            "local"
                | "ollama"
                | "codex"
                | "claude"
                | "agy"
                | "grok"
                | "glm"
                | "devin"
                | "openai"
                | "anthropic"
                | "xai"
                | "meta"
                | "acp"
                | "command"
        )
}

impl<'a> Report<'a> {
    fn plan(pool: &'a Pool, opts: &'a Options) -> Result<Self> {
        ssh_alias(&opts.host)?;
        ensure!(opts.host.len() <= 255, "expected a short SSH alias");
        let pool_sha256 = hash(pool)?;
        ensure!(
            opts.expect_pool.as_deref().is_none_or(valid),
            "invalid pool digest"
        );
        ensure!(
            opts.expect_pool.as_ref().is_none_or(|v| *v == pool_sha256),
            "pool changed"
        );
        // A changed pool may no longer list the host, so compare it first.
        fleet::allowed(pool, &opts.host)?;
        ensure!(
            opts.expect.as_deref().is_none_or(valid),
            "invalid peer review: pass the 64-character lowercase hex review_sha256 from --check"
        );
        let workers: Vec<_> = pool
            .resources
            .iter()
            .filter(|(_, r)| {
                !r.disabled && r.host.as_ref() == Some(&opts.host) && standard(&r.command)
            })
            .map(|(id, _)| id.as_str())
            .collect();
        let status = if workers.is_empty() {
            "custom"
        } else {
            "planned"
        };
        Ok(Self {
            version: 1,
            pool_sha256,
            host: &opts.host,
            worker_sha256: digest(WORKER),
            workers,
            status,
            installed_sha256: None,
            review_sha256: None,
            backup_sha256: None,
            why: None,
            help: None,
        })
    }

    fn held(&mut self, status: &'static str) {
        self.status = status;
        self.review_sha256 = None;
        self.installed_sha256 = None;
        self.backup_sha256 = None;
    }

    fn refused(&mut self, row: &Receipt) {
        self.held("unsafe");
        let (why, help) = row.repair();
        (self.why, self.help) = (Some(why), Some(help));
    }

    fn review(&self) -> Result<String> {
        hash(&("spool-peer-v1", PATH, self))
    }

    // Only a missing or previously published worker can have a review, so an
    // outdated one is recognized without connecting to the peer.
    fn possible(&mut self, expect: &str) -> Result<bool> {
        self.held("missing");
        let mut found = self.review()? == expect;
        self.status = "update";
        // The worker can be the one of today, and only its fence older.
        let own = self.worker_sha256.clone();
        for old in std::iter::once(own.as_str()).chain(PREVIOUS.iter().copied()) {
            if found {
                break;
            }
            self.installed_sha256 = Some(old.to_string());
            found = self.review()? == expect;
        }
        self.held("planned");
        Ok(found)
    }

    fn inspect(&mut self, result: Result<Receipt>) -> Result<()> {
        self.held("unavailable");
        let row = match result {
            Ok(row) => row,
            Err(error) => {
                eprintln!("spool: no usable answer from {}: {error:#}", self.host);
                return Ok(());
            }
        };
        if row.version != 1 || row.backup_sha256.is_some() {
            return Ok(());
        }
        self.status = match (row.status.as_str(), row.installed_sha256.as_deref()) {
            ("missing", None) => "missing",
            ("unsafe", None) => {
                self.refused(&row);
                return Ok(());
            }
            ("current", Some(s)) if s == self.worker_sha256 => "current",
            ("fence", Some(s)) if s == self.worker_sha256 => "update",
            ("different", Some(s)) if valid(s) && s != self.worker_sha256 => {
                if PREVIOUS.contains(&s) {
                    "update"
                } else {
                    "unmanaged"
                }
            }
            _ => return Ok(()),
        };
        self.installed_sha256 = row.installed_sha256;
        if matches!(self.status, "missing" | "update") {
            self.review_sha256 = Some(self.review()?);
        }
        Ok(())
    }
}

// Send the public payload on stdin only after an exact match. Arguments in
// Python source are fixed lowercase hex and a literal absence marker.
fn remote(pool: &Pool, report: &Report, install: bool) -> Result<Receipt> {
    let mut script = String::from(SETUP);
    let sha = &report.worker_sha256;
    let hex = |bytes: &[u8]| {
        bytes.iter().fold(String::new(), |mut hex, b| {
            let _ = write!(hex, "{b:02x}");
            hex
        })
    };
    let fence = if install { hex(FENCE) } else { String::new() };
    let own = digest(FENCE);
    writeln!(
        script,
        "\nFENCE = ('{own}', {PREVIOUS_FENCES:?}, '{fence}')"
    )?;
    if install {
        let before = report.installed_sha256.as_deref().unwrap_or("absent");
        // The worker can be the right one while its fence is older.
        ensure!(
            before == "absent" || before == sha || PREVIOUS.contains(&before),
            "unmanaged peer worker"
        );
        writeln!(script, "main('{sha}', '{before}', '{}')", hex(WORKER))?;
    } else {
        writeln!(script, "main('{sha}', None, None)")?;
    }
    fleet::invoke_script(pool, report.host, script.as_bytes(), &[], 30_000)
}

fn process(
    pool: &Pool,
    path: &Path,
    state: &Path,
    opts: &Options,
    mut invoke: impl FnMut(&Report, bool) -> Result<Receipt>,
) -> Result<Value> {
    let mut report = Report::plan(pool, opts)?;
    if report.workers.is_empty() {
        if opts.install {
            report.held("changed");
        }
        return Ok(json!(report));
    }
    if !opts.check && !opts.install {
        return Ok(json!(report));
    }
    if let Some(expect) = opts.expect.as_deref()
        && !report.possible(expect)?
    {
        report.held("changed");
        return Ok(json!(report));
    }
    report.inspect(invoke(&report, false))?;
    let Some(expect) = opts.expect.as_deref() else {
        return Ok(json!(report));
    };
    if !opts.install || report.review_sha256.as_deref() != Some(expect) {
        report.held(match report.status {
            "unavailable" => "unconfirmed",
            // A new review cannot help until the peer's path is repaired.
            "unsafe" => "unsafe",
            _ => "changed",
        });
        return Ok(json!(report));
    }
    // Setup competes with maintenance and dispatch through the same idle
    // barrier. The remote installer compares the old file again under lock.
    fs::create_dir_all(state)?;
    let _guard = upkeep::idle(state)?;
    // A pool that can no longer be read is not the reviewed one either.
    let now = crate::spec::read::<Pool>(path)
        .ok()
        .and_then(|p| hash(&p).ok());
    if now.as_ref() != Some(&report.pool_sha256) {
        report.held("changed");
        return Ok(json!(report));
    }
    let old = report.installed_sha256.clone();
    let success = if old.is_some() {
        "upgraded"
    } else {
        "installed"
    };
    let outcome = invoke(&report, true);
    report.held("unconfirmed");
    if let Ok(receipt) = outcome
        && receipt.version == 1
    {
        match (
            receipt.status.as_str(),
            receipt.installed_sha256.as_deref(),
            receipt.backup_sha256.as_deref(),
        ) {
            ("changed", None, None) => report.held("changed"),
            ("unsafe", None, None) => report.refused(&receipt),
            ("busy", None, None) => report.held("busy"),
            (op, Some(sha), backup)
                if op == success && sha == report.worker_sha256 && backup == old.as_deref() =>
            {
                // Losing either response must not turn into a second write.
                report.inspect(invoke(&report, false))?;
                if report.status == "current" {
                    report.status = success;
                    report.backup_sha256 = old;
                } else if report.status != "unsafe" {
                    // An unsafe path is a clear answer that needs repair.
                    report.held("unconfirmed")
                }
            }
            _ => (),
        }
    }
    Ok(json!(report))
}

pub fn run(pool: &Pool, path: &Path, state: &Path, opts: Options) -> Result<Value> {
    if opts.checkpoint {
        if let Some(file) = opts.read_checkpoint.as_deref() {
            return checkpoint::read_file(file);
        }
        if let Some(file) = opts.restore.as_deref() {
            return checkpoint::restore(state, path, file, opts.expect.as_deref());
        }
        return checkpoint::export(state);
    }
    process(pool, path, state, &opts, |report, install| {
        remote(pool, report, install)
    })
}

/// Renew what an earlier Spool put on this computer, without a review by hand.
/// A worker that a person changed stays, and so does a computer without one.
/// Says what `spool peer` would say.
pub(crate) fn follow(pool: &Pool, host: &str) -> Result<&'static str> {
    let opts = Options {
        host: host.into(),
        ..Options::default()
    };
    let mut report = Report::plan(pool, &opts)?;
    if report.workers.is_empty() {
        return Ok(report.status);
    }
    report.inspect(remote(pool, &report, false))?;
    ensure!(report.status != "unavailable", "no answer");
    if report.status != "update" {
        return Ok(report.status);
    }
    Ok(match remote(pool, &report, true)?.status.as_str() {
        "upgraded" => "upgraded",
        "busy" => "busy",
        // Somebody else was at it. The next look tells what came of it.
        _ => "changed",
    })
}

#[cfg(test)]
mod tests;
