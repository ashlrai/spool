//! Each public case is four small integers. Derive the expected transition
//! from the contract first, then run both sides through the real allocator.
use crate::{pace, quota::Usage, spec::Pool};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(super) type Numbers = [u8; 4];

#[derive(Clone, Copy)]
enum Rule {
    Alias,
    Busy,
    Grant,
    Tie,
    Weekly,
}

use Rule::*;

#[derive(Clone, Copy)]
pub(super) struct Challenge {
    rule: Rule,
    n: u64,
}

pub(super) fn challenges() -> impl Iterator<Item = Challenge> {
    [Alias, Busy, Grant, Tie, Weekly]
        .into_iter()
        .flat_map(|rule| {
            let first = if matches!(rule, Busy | Grant) { 2 } else { 1 };
            (first..first + 3).map(move |n| Challenge { rule, n })
        })
}

#[derive(Serialize, Deserialize, Debug, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Evidence {
    change: String,
    pub(super) before: [u64; 2],
    pub(super) after: [u64; 2],
    shared_units: [u64; 2],
}

impl Challenge {
    pub(super) fn id(self) -> String {
        let name = match self.rule {
            Alias => "alias",
            Busy => "busy",
            Grant => "grant",
            Tie => "tie",
            Weekly => "weekly",
        };
        format!("{name}-{}", self.n)
    }

    pub(super) fn title(self) -> String {
        let n = self.n;
        match self.rule {
            Alias => format!("Shared limit · A gets {n}"),
            Busy => format!("Busy slot · {n}-unit gap"),
            Grant => format!("Expiring credit · B loses {n}"),
            Tie => format!("Deadline tie · B loses {n}"),
            Weekly => format!("Weekly plan · B starts at {n}"),
        }
    }

    fn description(self) -> &'static str {
        match self.rule {
            Alias => {
                "A worker inherits a limit and names it again. Check that each call spends it once."
            }
            Busy => "One worker loses its only slot. Check which whole call still fits this hour.",
            Grant => {
                "An extra unit of early credit changes how many calls another worker can make."
            }
            Tie => {
                "Two writers have equal targets. A one-second difference can change who goes first."
            }
            Weekly => {
                "Access ends in two hours. Check how Spool budgets the final calls on a weekly plan."
            }
        }
    }

    fn change(self) -> &'static str {
        match self.rule {
            Alias | Weekly => "Add one shared unit",
            Busy => "Occupy B's only slot",
            Grant => "Add one credit unit for A",
            Tie => "Delay B's credit expiry by one second",
        }
    }

    fn conditions(self) -> String {
        let n = self.n;
        let rule = match self.rule {
            Alias => format!(
                "A is cheaper than B (a < b). A spends first, making exactly {n} calls from c. \
                 B makes at least one call with the remaining shared units. Adding one unit to \
                 s must enable exactly one more B call while leaving A unchanged."
            ),
            Busy => format!(
                "B costs at least two units. A costs exactly {n} more than B. Set c to cover \
                 at least two A calls and s to cover at least twice c. A week's worth of units \
                 divided by 168 hours rounds up to one unit. The hourly budget rises to the \
                 cheapest available call. Only B can run until its slot is occupied, then only A."
            ),
            Grant => format!(
                "A costs more than B and B costs at least two units. A spends first from c \
                 expiring credits. B uses the remaining shared units. Increasing c by one must \
                 give A one more call and cost B exactly {n} calls. Both still run at least once."
            ),
            Tie => format!(
                "A costs less than B. Both must be able to afford the same whole number of calls \
                 individually (floor(c/a) = floor(s/b)). B has an extra credit expiring at the \
                 common deadline so B goes first. If this credit expires one second later, A \
                 goes first. B must lose exactly {n} calls in the second scenario."
            ),
            Weekly => format!(
                "A costs more than B. Choose an even s. Access ends in two hours, so the hourly \
                 budget is half of s rounded up. A goes first and spends as many of its c \
                 units as possible within this budget. B gets exactly {n} calls from what is left. \
                 Adding one unit to s must enable exactly one more B call while leaving A unchanged."
            ),
        };
        format!(
            "Writers A and B cost a and b units per whole call (each 1..8). A can spend up to c \
             units (a..32). Both draw from the same balance s (c < s <= 64 and s >= b). {rule}"
        )
    }

    pub(super) fn goal(self) -> String {
        format!(
            "Replace the empty fixture with a JSON array [a,b,c,s] of four unsigned integers only. {}",
            self.conditions()
        )
    }

    pub(super) fn prompt(self) -> String {
        let template = json!({"version":1, "challenge":self.id(), "values":[null,null,null,null]});
        format!(
            "Find one example for Spool's hourly allocation test.\n\n{}\n\n\
             Return only the JSON object below with the four nulls replaced by \
             the integers a, b, c, s in that order. Omit Markdown and commentary.\n{template}",
            self.conditions()
        )
    }

    pub(super) fn summary(self, covered: bool) -> Value {
        json!({
            "id":self.id(), "title":self.title(), "description":self.description(),
            "goal":self.goal(), "prompt":self.prompt(),
            "status":if covered { "covered" } else { "open" },
        })
    }

    // Closed-form controls independent of the engine's priority and budget
    // logic. A bad proposal fails the task. An engine disagreement is an
    // infrastructure error and must never solicit a different answer.
    fn expected(self, values: Numbers) -> Option<[[u64; 2]; 2]> {
        let [a, b, c, s] = values.map(u64::from);
        if !(1..=8).contains(&a)
            || !(1..=8).contains(&b)
            || !(a..=32).contains(&c)
            || !(c + 1..=64).contains(&s)
            || s < b
        {
            return None;
        }
        let x = c / a;
        let y = (s - a * x) / b;
        let n = self.n;
        match self.rule {
            Alias if a < b && x == n && y > 0 && (s + 1 - a * x) / b == y + 1 => {
                Some([[x, y], [x, y + 1]])
            }
            Busy if b >= 2 && a == b + n && c >= a * 2 && s >= c * 2 => Some([[0, 1], [1, 0]]),
            Grant
                if b >= 2
                    && a > b
                    && (c + 1) / a == x + 1
                    && y > n
                    && (s - a * (x + 1)) / b == y - n =>
            {
                Some([[x, y], [x + 1, y - n]])
            }
            Tie if a < b && x == s / b && x == y + n => Some([[(s - b * x) / a, x], [x, y]]),
            Weekly if a > b && s.is_multiple_of(2) => {
                // The hourly share can bind before A reaches its own cap.
                // Reject the boundary if the extra unit goes to A instead.
                let hourly = s / 2;
                let calls = c.min(hourly) / a;
                (calls == c.min(hourly + 1) / a && hourly + 1 == a * calls + (n + 1) * b)
                    .then_some([[calls, n], [calls, n + 1]])
            }
            _ => None,
        }
    }

    // The bundled offline worker searches the public input space. It never
    // runs the allocator, reads the answer file or supplies expected results.
    pub(super) fn example(self) -> Result<Numbers> {
        for a in 1..=8 {
            for b in 1..=8 {
                for c in a..=32 {
                    for s in c + 1..=64 {
                        let values = [a, b, c, s];
                        if self.expected(values).is_some() {
                            return Ok(values);
                        }
                    }
                }
            }
        }
        anyhow::bail!("no example for this challenge")
    }

    fn check_mix(self, values: Numbers, changed: bool, calls: [u64; 2]) -> Result<u64> {
        let [a, b, c, s] = values.map(u64::from);
        let step = u64::from(changed);
        let shared = if matches!(self.rule, Alias | Weekly) {
            s + step
        } else {
            s
        };
        let busy = matches!(self.rule, Busy) && changed;
        let end = match self.rule {
            Busy => 604800,
            Weekly => 7200,
            _ => 3600,
        };
        let group = |limit, expiry| {
            json!({
                "billing":"subscription","limit":limit,"slots":1,"expires_at":expiry,"windows":["shared"]
            })
        };
        let writer = |name, units| {
            json!({
                "group":name,"units":units,"context_bytes":8192,"command":["unused"]
            })
        };
        let mut config = json!({
            "version":1,"default":"a",
            "groups":{"a":group(c,1800),"b":group(128,end)},
            "windows":{"shared":{"kind":"rolling","seconds":604800,"limit":shared}},
            "resources":{"a":writer("a",a),"b":writer("b",b)},
            "actions":{"a":{"writer":"a"},"b":{"writer":"b"}}
        });
        // A repeats the shared window inherited from its account.
        config["resources"]["a"]["windows"] = json!(["shared"]);
        if matches!(self.rule, Grant) {
            config["groups"] = json!({"pair":group(s,end)});
            for id in ["a", "b"] {
                config["resources"][id]["group"] = json!("pair");
            }
            config["windows"]["credit"] =
                json!({"kind":"expires","expires_at":1800,"limit":c+step});
            config["resources"]["a"]["windows"] = json!(["shared", "credit"]);
        } else if matches!(self.rule, Tie) {
            config["groups"]["a"]["expires_at"] = json!(end);
            config["windows"]["credit"] =
                json!({"kind":"expires","expires_at":end+step,"limit":128});
            config["resources"]["b"]["windows"] = json!(["credit"]);
        }
        let pool: Pool = serde_json::from_value(config)?;
        pool.validate()?;
        let mut data = json!({"as_of":0,"windows":Usage::default().report(&pool,0)});
        for (name, account) in &pool.groups {
            data["groups"][name] =
                json!({"remaining":account.limit,"active":u8::from(name == "b" && busy)});
        }
        pace::add_report(&pool, &mut data);
        let mix = &data["pace"]["mix"];
        let expected = if busy {
            json!({"a":calls[0]})
        } else {
            json!({"a":calls[0],"b":calls[1]})
        };
        let spent = a * calls[0] + b * calls[1];
        ensure!(
            mix["calls"] == expected && mix["windows"]["shared"]["planned"] == spent,
            "hourly allocation disagrees with the public control for {} ({values:?}, changed={changed})",
            self.id()
        );
        Ok(spent)
    }

    pub(super) fn replay(self, values: Numbers) -> Result<Option<Evidence>> {
        let Some([before, after]) = self.expected(values) else {
            return Ok(None);
        };
        let units = [
            self.check_mix(values, false, before)?,
            self.check_mix(values, true, after)?,
        ];
        Ok(Some(Evidence {
            change: self.change().into(),
            before,
            after,
            shared_units: units,
        }))
    }
}
