//! Route one received Slack reply to a local inbox. The webview selects
//! a source and recipient, never the body or a service destination.
use super::*;

fn hex(s: &str, length: usize) -> bool {
    s.len() == length
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(super) fn local_copy(
    pool: &str,
    source: &str,
    agent: &str,
    expect: Option<&str>,
    call: impl FnOnce(&[&str]) -> Result<Value>,
) -> Result<Value> {
    ensure!(
        hex(pool, 64)
            && source
                .strip_prefix("inbound-")
                .is_some_and(|id| hex(id, 48))
            && agent.len() <= 64
            && agent
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && !matches!(agent, "operator" | "leader"),
        "Invalid handoff selection"
    );
    let mut args = vec![
        "bus",
        "--expect-pool",
        pool,
        "relay",
        "--source",
        source,
        "--agent",
        identifier(agent)?,
    ];
    if let Some(digest) = expect {
        ensure!(hex(digest, 64), "Invalid handoff review");
        args.extend(["--expect", digest]);
    }
    let row = call(&args)?;
    let invalid = "Unable to confirm local handoff";
    ensure!(row["source"] == source && row["agent"] == agent, invalid);
    let root = identifier(row["root"].as_str().context(invalid)?)?;
    // Select only local fields. An accepted copy has no text in its receipt.
    if expect.is_none() {
        let text = row["text"].as_str().context(invalid)?;
        let digest = row["expect"].as_str().context(invalid)?;
        ensure!(
            !text.trim().is_empty() && text.len() <= 4096 && hex(digest, 64),
            invalid
        );
        Ok(json!({"source":source,"agent":agent,"root":root,"text":text,"expect":digest}))
    } else {
        let id = row["id"].as_str().context(invalid)?;
        ensure!(
            id.strip_prefix("relay-").is_some_and(|s| hex(s, 48))
                && matches!(row["state"].as_str(), Some("queued" | "existing")),
            invalid
        );
        Ok(json!({"source":source,"agent":agent,"root":root,"id":id,"state":row["state"]}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_and_confirmation_have_separate_local_responses() {
        let pool = "a".repeat(64);
        let source = format!("inbound-{}", "b".repeat(48));
        let digest = "c".repeat(64);
        let receipt = format!("relay-{}", "d".repeat(48));
        let body = "External text";
        let preview = local_copy(&pool, &source, "qa", None, |args| {
            assert_eq!(
                args,
                [
                    "bus",
                    "--expect-pool",
                    &pool,
                    "relay",
                    "--source",
                    &source,
                    "--agent",
                    "qa"
                ]
            );
            Ok(
                json!({"source":source,"agent":"qa","root":"local","text":body,
                      "expect":digest,"external_id":"omitted"}),
            )
        })
        .unwrap();
        assert_eq!(preview["text"], body);
        assert!(preview.get("external_id").is_none());
        for state in ["queued", "existing"] {
            let copy = local_copy(&pool, &source, "qa", Some(&digest), |args| {
                assert_eq!(&args[8..], ["--expect", &digest]);
                assert!(!args.contains(&body));
                Ok(
                    json!({"source":source,"agent":"qa","root":"local","id":receipt,
                           "text":body,"state":state,"target":"omitted"}),
                )
            })
            .unwrap();
            assert_eq!(
                copy,
                json!({"source":source,"agent":"qa","root":"local",
                                  "id":receipt,"state":state})
            );
        }
        for agent in ["operator", "leader", "--live", "other,qa"] {
            assert!(local_copy(&pool, &source, agent, None, |_| unreachable!()).is_err());
        }
        assert!(local_copy(&pool, &source, "qa", Some(""), |_| unreachable!()).is_err());
        assert!(local_copy(&pool, "local", "qa", None, |_| unreachable!()).is_err());
        assert!(
            local_copy(&pool, &source, "qa", None, |_| Ok(json!({
                "source":source,"agent":"different","root":"local","text":body,"expect":digest
            })))
            .is_err()
        );
        assert!(
            serde_json::from_value::<Request>(json!({
                "op":"busRelay","poolSha256":pool,"source":source,"agent":"qa","text":body
            }))
            .is_err()
        );
    }
}
