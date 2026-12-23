//! The keys and accounts of the person at this computer. The engine keeps
//! them. A value goes to its stdin once, and no operation reads one back.
use super::{Bridge, path_str};
use crate::{
    dialog,
    requests::Request,
    session::{Workspace, identifier},
};
use anyhow::{Result, bail};
use serde_json::{Value, json};

impl Bridge {
    pub(super) fn keys(&self, ws: &Workspace, request: Request) -> Result<Value> {
        let call = |args: &[&str], input: Option<Value>| {
            // The pool may have changed while a file was chosen.
            ws.validate(&ws.token)?;
            self.engine.json(Some(&ws.file), args, input)
        };
        // Written as one word with its option, or after `--`, no text from the
        // page is taken for an option. The engine checks what it says.
        match request {
            Request::Keys {} => {
                let mut all = call(&["vault", "list"], None)?;
                all["accounts"] = call(&["account", "list"], None)?["accounts"].take();
                Ok(all)
            }
            Request::KeyAdd {
                name,
                hosts,
                open,
                replace,
                secret,
            } => {
                let hosts: Vec<_> = hosts.iter().map(|h| format!("--for={h}")).collect();
                let mut args = vec!["vault", "set"];
                args.extend(hosts.iter().map(String::as_str));
                if open {
                    args.push("--open");
                }
                if replace {
                    args.push("--replace");
                }
                args.extend(["--", &name]);
                call(&args, Some(json!(secret)))
            }
            Request::KeyImport { clean } => {
                let Some(file) = dialog::any_file("Choose a .env file") else {
                    return Ok(Value::Null);
                };
                let mut args = vec!["vault", "import"];
                if clean {
                    args.push("--clean");
                }
                args.extend(["--", path_str(&file)?]);
                call(&args, None)
            }
            Request::KeyForget { name } => call(&["vault", "remove", "--", &name], None),
            Request::AccountAdd {
                name,
                owners,
                email,
                ssh_key,
            } => {
                let owners: Vec<_> = owners.iter().map(|o| format!("--owner={o}")).collect();
                let email = format!("--email={email}");
                let mut args = vec!["account", "add", &email];
                args.extend(owners.iter().map(String::as_str));
                let key;
                if let Some(own) = ssh_key {
                    let file = match own {
                        true => dialog::any_file("Choose an SSH key"),
                        false => Some(Default::default()),
                    };
                    let Some(file) = file else {
                        return Ok(Value::Null);
                    };
                    key = format!("--ssh-key={}", path_str(&file)?);
                    args.push(&key);
                }
                args.extend(["--", identifier(&name)?]);
                call(&args, None)
            }
            Request::AccountForget { name } => call(&["account", "remove", "--", &name], None),
            _ => bail!("Unexpected request"),
        }
    }
}
