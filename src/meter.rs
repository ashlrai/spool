//! Read-only commands translate a provider's public usage signal to a small
//! allowlisted envelope. They never receive the mission, ledger, or other meters.
use crate::{quota::Window, spec::*, store::*, transport};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, io::Read, path::Path, thread};

const MAX_BYTES: usize = 65_536;

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Collector {
    command: Vec<String>,
    #[serde(default)]
    env: Vec<String>,
    windows: Vec<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    version: u8,
    observed_at: u64,
    #[serde(deserialize_with = "unique_windows")]
    #[schemars(with = "Map<Reading>")]
    windows: Map<Reading>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Reading {
    #[schemars(range(max = 10000))]
    remaining_bps: u16,
    reset_at: u64,
}

// A duplicate reading must never overwrite a tighter limit in the same envelope.
fn unique_windows<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Map<Reading>, D::Error> {
    struct Windows;
    impl<'de> serde::de::Visitor<'de> for Windows {
        type Value = Map<Reading>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map with distinct window names")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut access: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut values = Map::new();
            while let Some((key, value)) = access.next_entry()? {
                if values.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate window"));
                }
            }
            Ok(values)
        }
    }
    d.deserialize_map(Windows)
}

pub fn validate(pool: &Pool) -> Result<()> {
    let mut assigned = BTreeSet::new();
    for (id, c) in &pool.collectors {
        identifier(id)?;
        ensure!(
            c.command.first().is_some_and(|s| !s.trim().is_empty())
                && c.command.iter().all(|s| !s.contains('\0'))
                && !c.windows.is_empty(),
            "invalid collector {id}"
        );
        for name in &c.env {
            identifier(name)?;
        }
        for name in &c.windows {
            ensure!(
                assigned.insert(name)
                    && matches!(pool.windows.get(name), Some(Window::Observed { .. })),
                "collector {id} requires unique observed windows"
            );
        }
    }
    Ok(())
}

impl Sample {
    fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= MAX_BYTES, "observation exceeds 64 KiB");
        let sample: Self =
            serde_json::from_slice(bytes).map_err(|_| anyhow::anyhow!("invalid observation"))?;
        ensure!(
            sample.version == 1 && !sample.windows.is_empty(),
            "expected observation v1 with readings"
        );
        Ok(sample)
    }

    fn apply(&self, pool: &Pool, ledger: &mut Ledger, at: u64) -> Result<()> {
        let mut usage = ledger.usage.clone();
        for (id, value) in &self.windows {
            usage.observe(
                pool,
                id,
                value.remaining_bps,
                value.reset_at,
                self.observed_at,
                at,
            )?;
        }
        ledger.usage = usage;
        for id in self.windows.keys() {
            ledger.unavailable.remove(id);
        }
        Ok(())
    }
}

pub fn observe(pool: &Pool, state: &Path) -> Result<Value> {
    let mut bytes = vec![];
    std::io::stdin()
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let sample = Sample::parse(&bytes)?;
    fs::create_dir_all(state)?;
    change(state, |l| sample.apply(pool, l, now()))?;
    Ok(
        json!({"version":1,"observed_at":sample.observed_at,"accepted":sample.windows.keys().collect::<Vec<_>>()}),
    )
}

fn fetch(c: &Collector) -> Result<Sample> {
    let wd = tempfile::tempdir()?;
    let start = now();
    let result = transport::invoke(&c.command, wd.path(), &[], 20_000, MAX_BYTES, &c.env)?;
    ensure!(result.success, "collector unavailable");
    let sample = Sample::parse(&result.stdout)?;
    ensure!(
        sample.observed_at >= start
            && sample.windows.len() == c.windows.len()
            && c.windows.iter().all(|id| sample.windows.contains_key(id)),
        "collector snapshot mismatch"
    );
    Ok(sample)
}

/// Poll up to four sources concurrently outside the lock. A failed refresh
/// blocks exactly those windows until a new valid sample arrives.
pub fn refresh(pool: &Pool, state: &Path) -> Result<Map<bool>> {
    let mut outcomes = Map::new();
    if pool.collectors.is_empty() {
        return Ok(outcomes);
    }
    fs::create_dir_all(state)?;
    let mut samples = vec![];
    for chunk in pool.collectors.iter().collect::<Vec<_>>().chunks(4) {
        thread::scope(|scope| {
            let threads: Vec<_> = chunk
                .iter()
                .map(|&(id, c)| (id, c, scope.spawn(move || fetch(c))))
                .collect();
            for (id, c, h) in threads {
                samples.push((id, c, h.join().ok().and_then(Result::ok)));
            }
        });
    }
    change(state, |ledger| {
        let at = now();
        for (id, c, sample) in samples {
            let applied = sample.is_some_and(|s| s.apply(pool, ledger, at).is_ok());
            if !applied {
                ledger.unavailable.extend(c.windows.iter().cloned());
            }
            outcomes.insert(id.clone(), applied);
        }
        Ok(())
    })?;
    Ok(outcomes)
}

pub fn usage(pool: &Pool, state: &Path, collect: bool) -> Result<Value> {
    let collectors = if collect {
        refresh(pool, state)?
    } else {
        Map::new()
    };
    let ledger = Ledger::load(state)?;
    let at = now();
    let accounts:Map<_>=pool.groups.iter().map(|(id,g)|{
        let used=ledger.spent.get(id).copied().unwrap_or(0);
        let active=ledger.pending.values().flat_map(|r|&r.groups).filter(|k|*k==id).count();
        let expired=g.expires_at.is_some_and(|t|t<=at);
        (id.clone(),json!({"billing":g.billing,"windows":g.windows,"used":used,"limit":g.limit,
            "remaining":if expired{0}else{g.limit.saturating_sub(used)},"active":active,"slots":g.slots,
            "expires_at":g.expires_at,"expired":expired}))
    }).collect();
    let status = if collectors.values().all(|ok| *ok) {
        "ok"
    } else {
        "blocked"
    };
    Ok(
        json!({"version":1,"status":status,"as_of":at,"pool_sha256":hash(pool)?,
        "groups":accounts,"spent":ledger.spent,"collectors":collectors,"windows":ledger.balances(pool,at),"pending":ledger.pending}),
    )
}

/// Common account shapes. A fully available period budgets 100 normalized
/// dispatch units. Keep the original provider percentage alongside this estimate.
pub fn configure(pool: &mut Pool, script: &Path, names: &[String]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for source in names {
        let provider = if source == "codex-dual" {
            "codex"
        } else {
            source.as_str()
        };
        ensure!(
            seen.insert(provider),
            "choose a single tracking profile per provider"
        );
        let mut command = vec![
            "python3".into(),
            "-I".into(),
            script
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("expected UTF-8 path"))?
                .into(),
            provider.to_owned(),
            "--fetch".into(),
        ];
        let mut windows = vec![];
        let mut map = |source: &str, id: &str| {
            windows.push(id.to_owned());
            pool.windows.insert(
                id.to_owned(),
                Window::Observed {
                    limit: 100,
                    max_age_seconds: 300,
                },
            );
            command.extend(["--map".into(), format!("{source}={id}")]);
        };
        match provider {
            "codex" => {
                map("primary", "codex-primary");
                if source == "codex-dual" {
                    map("secondary", "codex-secondary");
                }
                command.extend(["--limit-id".into(), "codex".into()]);
            }
            "agy" => {
                map("5h", "google-short");
                map("weekly", "google-week");
                command.extend(["--group".into(), "Gemini Models".into()]);
            }
            "claude" => {
                // Claude sends limits passively on its status line.
                map("five_hour", "claude-short");
                map("seven_day", "claude-week");
            }
            _ => anyhow::bail!("unknown tracking profile"),
        }
        if let Some(group) = pool.groups.get_mut(provider) {
            group.windows = windows.clone();
        }
        if provider != "claude" {
            pool.collectors.insert(
                provider.into(),
                Collector {
                    command,
                    env: vec!["HOME".into()],
                    windows,
                },
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_duplicate_window_can_override_a_zero_balance() {
        let raw=br#"{"version":1,"observed_at":100,"windows":{"one":{"remaining_bps":0,"reset_at":110},"one":{"remaining_bps":10000,"reset_at":110}}}"#;
        assert!(Sample::parse(raw).is_err());
    }
}
