//! When npm may load the packages of a project that nobody here knows.
//!
//! npm takes a package from wherever the project says: a repository, a folder beside it, any
//! address. So Spool reads first what the project says. Each package has to come from the registry
//! and have its hash in the lock file, which npm compares. Where that file leaves something out,
//! npm looks into the manifests again, so these may not name another place either.
use super::*;

const REGISTRY: &str = "https://registry.npmjs.org/";
const LOCKS: [&str; 2] = ["npm-shrinkwrap.json", "package-lock.json"];
const MANIFEST: &str = "package.json";

/// Whether this file says which packages npm loads.
pub(super) fn says(file: &str) -> bool {
    file == MANIFEST || LOCKS.contains(&file)
}

pub(super) fn load(dir: &Path, clone: &Path, names: &[String]) -> Result<Found> {
    let has = |file: &&str| names.iter().any(|name| name == file);
    let Some(lock) = LOCKS.into_iter().find(has) else {
        return Ok(None);
    };
    let mut text: Value = spec::read(&clone.join(lock)).unwrap_or_default();
    let Some(mut own) = proven(&text, names) else {
        return Ok(None);
    };
    for name in &own {
        let about: Value = spec::read(&clone.join(name)).unwrap_or_default();
        let folder = name.strip_suffix(MANIFEST).unwrap_or_default();
        let member = |path: &str| member(folder, path, names);
        if !about.is_object() || !only_registry(&about, &member) {
            return Ok(None);
        }
    }
    let over = dir.join(OVER);
    super::lay(clone, &own, &over)?;
    // npm 6 goes by this part, which nobody looked at.
    text.as_object_mut().map(|text| text.remove("dependencies"));
    fs::write(over.join(lock), text.to_string())?;
    own.push(lock.to_owned());
    // npm takes no file for both of the first two. It finds no Git there, so it copies nothing.
    let [user, all, cache, git] = ["user", "all", "npm", "git"].map(|name| dir.join(name));
    let env = [
        ("npm_config_userconfig", user.as_os_str()),
        ("npm_config_globalconfig", all.as_os_str()),
        ("npm_config_cache", cache.as_os_str()),
        ("npm_config_git", git.as_os_str()),
        ("npm_config_registry", REGISTRY.as_ref()),
        ("npm_config_ignore_scripts", "true".as_ref()),
        // Or a member of the project would lie there as it was, and not as it is in the copy.
        ("npm_config_install_links", "false".as_ref()),
        ("npm_config_update_notifier", "false".as_ref()),
    ];
    let run = ["npm", "ci", "--ignore-scripts", "--no-audit", "--no-fund"];
    let got = super::load(&over, &run, &env)?;
    // An agent may have changed these in the copy.
    for name in own {
        fs::remove_file(over.join(name))?;
    }
    Ok(got.then_some("export npm_config_offline=true"))
}

/// The manifests that belong to this lock file, if it proves each package and needs one.
fn proven(lock: &Value, names: &[String]) -> Option<Vec<String>> {
    let all = lock["packages"].as_object()?;
    let own = |at: &str| !at.split('/').any(|part| part == "node_modules");
    let mut manifests = vec![];
    for (at, about) in all {
        let (at, mine) = (at.as_str(), own(at));
        let member = |path: &str| mine && member(at, path, names);
        let fine = (at.is_empty() || inside(at))
            && only_registry(about, &member)
            && if mine {
                let manifest = format!("{at}/{MANIFEST}");
                manifests.push(manifest.trim_start_matches('/').to_owned());
                names.contains(manifests.last()?)
            } else if about["link"] == true {
                let to = about["resolved"].as_str();
                to.is_some_and(|to| own(to) && all.contains_key(to))
            } else {
                package(at, about) || about["resolved"].is_null() && bundled(at, about, all)
            };
        if !fine {
            return None;
        }
    }
    let known = [2, 3].map(Value::from).contains(&lock["lockfileVersion"]);
    (known && manifests.len() < all.len()).then_some(manifests)
}

/// Whether it comes from the registry under its own name, and the lock file has its hash.
fn package(at: &str, about: &Value) -> bool {
    let name = at.rsplit_once("/node_modules/").map(|(_, name)| name);
    let name = name.or(at.strip_prefix("node_modules/")).unwrap_or(at);
    let name = about["name"].as_str().unwrap_or(name);
    let file = about["resolved"].as_str().and_then(|from| {
        let path = from.strip_prefix(REGISTRY)?.strip_prefix(name)?;
        path.strip_prefix("/-/")?.strip_suffix(".tgz")
    });
    let hash = about["integrity"].as_str();
    let hash = hash.and_then(|hash| hash.strip_prefix("sha512-")?.strip_suffix("=="));
    let base64 = |c: char| c.is_ascii_alphanumeric() || "+/".contains(c);
    // A package with a lock file of its own brings others, and nobody has looked at these.
    about["hasShrinkwrap"] != true
        && is_name(name)
        && file.is_some_and(is_part)
        && hash.is_some_and(|hash| hash.len() == 86 && hash.chars().all(base64))
}

/// Whether it came inside of another package, whose hash covers it.
fn bundled(at: &str, about: &Value, all: &serde_json::Map<String, Value>) -> bool {
    let mut above = std::iter::successors(above(at), |at| above(at));
    about["inBundle"] == true && above.any(|at| all.get(at).is_some_and(|about| package(at, about)))
}

/// The package, or the member of the project, in whose folder this one lies.
fn above(at: &str) -> Option<&str> {
    Some(at.rsplit_once("/node_modules/")?.0)
}

/// Whether all that it needs are packages of the registry and, where it may name some, members
/// of the project.
fn only_registry(about: &Value, member: &dyn Fn(&str) -> bool) -> bool {
    let kinds = [
        "dependencies",
        "devDependencies",
        "optionalDependencies",
        "peerDependencies",
    ];
    let mut needs = kinds.iter().map(|kind| &about[kind]);
    let spec = |spec: &Value| {
        let spec = spec.as_str().unwrap_or(":");
        is_range(spec) || spec.strip_prefix("file:").is_some_and(member)
    };
    needs.all(|all| all.is_null() || all.as_object().is_some_and(|all| all.values().all(spec)))
        && overrides(&about["overrides"])
}

/// What a project wants for the packages that others need.
fn overrides(all: &Value) -> bool {
    match all {
        Value::Null => true,
        Value::String(spec) => is_range(spec) || spec.strip_prefix('$').is_some_and(is_name),
        Value::Object(all) => all.values().all(overrides),
        _ => false,
    }
}

/// Whether the registry finds a version by this: a range, a tag, or both for a package of
/// another name.
fn is_range(spec: &str) -> bool {
    let (name, range) = match spec
        .strip_prefix("npm:")
        .map(|other| other.rsplit_once('@'))
    {
        None => (None, spec),
        Some(Some((name, range))) if !name.is_empty() => (Some(name), range),
        Some(_) => (spec.strip_prefix("npm:"), ""),
    };
    let fine = |c: char| c.is_ascii_alphanumeric() || "-_.~^*+<>=| ".contains(c);
    // npm looks for a file or a folder then.
    let file = [".tgz", ".tar", ".tar.gz"];
    let file = file
        .iter()
        .any(|end| range.to_ascii_lowercase().ends_with(end));
    name.is_none_or(is_name) && range.chars().all(fine) && !range.starts_with('.') && !file
}

fn is_name(name: &str) -> bool {
    match name.strip_prefix('@') {
        Some(name) => name
            .split_once('/')
            .is_some_and(|(scope, name)| is_part(scope) && is_part(name)),
        None => is_part(name),
    }
}

/// One part of a name or of an address, that is no way to another folder.
fn is_part(part: &str) -> bool {
    let fine = |c: char| c.is_ascii_alphanumeric() || "-_.~+".contains(c);
    !part.is_empty() && !part.starts_with('.') && part.chars().all(fine)
}

/// Whether this is a folder of the project, in words that npm reads in no other way.
fn inside(path: &str) -> bool {
    spec::source_path(path) && !path.contains(['~', ':', '%', '?', '#'])
}

/// Whether this path in a manifest of that folder leads to another folder with one.
fn member(folder: &str, path: &str, names: &[String]) -> bool {
    let mut at: Vec<_> = folder.split_terminator('/').collect();
    for part in path.split_terminator('/') {
        match part {
            "" => return false,
            "." => {}
            ".." if at.pop().is_none() => return false,
            ".." => {}
            part => at.push(part),
        }
    }
    let at = at.join("/");
    let manifest = format!("{at}/{MANIFEST}");
    let manifest = manifest.trim_start_matches('/');
    (at.is_empty() || inside(&at)) && names.iter().any(|name| name == manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lock(more: Value) -> Value {
        let hash = format!("sha512-{}==", "a".repeat(86));
        let from = |path: &str| format!("{REGISTRY}{path}.tgz");
        let mut lock = json!({"lockfileVersion":3,"packages":{
            "":{"dependencies":{"a":"*","b":"^1.0.0 || >=2 <3","c":"npm:@x/c@latest"},
                "devDependencies":{"own":"file:./libs/own/"}},
            "libs/own":{"dependencies":{"other":"file:../other"}},"libs/other":{},
            "node_modules/own":{"resolved":"libs/own","link":true},
            "node_modules/a":{"resolved":from("a/-/a-1.0.0"),"integrity":hash},
            "node_modules/a/node_modules/@x/in":{"version":"1.0.0","inBundle":true},
            "libs/own/node_modules/b":{"resolved":from("b/-/b-1.0.0-rc.1+2"),"integrity":hash},
            "node_modules/c":{"name":"@x/c","resolved":from("@x/c/-/c-1.0.0"),"integrity":hash}}});
        for (at, change) in more.as_object().unwrap() {
            let about = &mut lock["packages"][at];
            let mut all = about.as_object().cloned().unwrap_or_default();
            all.extend(change.as_object().unwrap().clone());
            *about = json!(all);
        }
        lock
    }

    #[test]
    fn a_lock_file_proves_each_package_and_names_no_other_place() {
        let names = [
            "package.json",
            "libs/other/package.json",
            "libs/own/package.json",
        ];
        let names = names.map(str::to_owned);
        let fine = |lock: &Value| proven(lock, &names);
        let mut all = fine(&lock(json!({}))).unwrap();
        all.sort();
        assert_eq!(all, [&*names[1], &names[2], &names[0]]);
        let weak = format!("sha1-{}=", "a".repeat(27));
        for other in [
            // Another place.
            json!({"node_modules/a":{"resolved":"git+ssh://git@x/a.git#1"}}),
            json!({"node_modules/a":{"resolved":"https://registry.npmjs.org.x/a/-/a-1.0.0.tgz"}}),
            json!({"node_modules/a":{"resolved":format!("{REGISTRY}b/-/b-1.0.0.tgz")}}),
            json!({"node_modules/a":{"resolved":format!("{REGISTRY}a/-/../../b/-/b-1.0.0.tgz")}}),
            json!({"node_modules/a":{"resolved":null}}),
            json!({"node_modules/a":{"hasShrinkwrap":true}}),
            // No hash, or one that npm skips.
            json!({"node_modules/a":{"integrity":null}}),
            json!({"node_modules/a":{"integrity":weak}}),
            json!({"node_modules/a":{"integrity":"sha512-AAAA=="}}),
            json!({"node_modules/in":{"version":"1.0.0","inBundle":true}}),
            json!({"libs/own/node_modules/in":{"version":"1.0.0","inBundle":true}}),
            // Out of the project.
            json!({"../own":{}}),
            json!({"libs/../../own":{}}),
            json!({"/own":{}}),
            json!({"libs/nobody":{}}),
            json!({"node_modules/../../own":{"resolved":"libs/own","link":true}}),
            json!({"node_modules/own":{"resolved":"../own"}}),
            json!({"node_modules/own":{"resolved":"node_modules/a"}}),
        ] {
            assert_eq!(fine(&lock(other.clone())), None, "{other}");
        }
        for (name, value) in [("lockfileVersion", json!(1)), ("packages", json!({"":{}}))] {
            let mut lock = lock(json!({}));
            lock[name] = value;
            assert_eq!(fine(&lock), None, "{name}");
        }
        // What one of these says that it needs.
        for spec in [
            "owner/a",
            "github:owner/a",
            "git://x/a",
            "git@x.y:a",
            "https://x/a.tgz",
            "npm:../a",
            "workspace:*",
            "a.tar.gz",
            "..",
            "~/a",
            "file:../a",
            "file:/libs/own",
            "file:/../libs/own",
            "file:~/libs/own",
            "file:libs/%6fwn",
            "file:libs/own/../../..",
        ] {
            for at in ["", "node_modules/a"] {
                for kind in ["dependencies", "devDependencies", "peerDependencies"] {
                    let other = json!({at:{kind:{"z":spec}}});
                    assert_eq!(fine(&lock(other)), None, "{at} {kind} {spec}");
                }
            }
            let other = json!({"":{"overrides":{"a":{".":"1","b":spec}}}});
            assert_eq!(fine(&lock(other)), None, "{spec}");
        }
        let other = json!({"node_modules/a":{"dependencies":{"own":"file:libs/own"}}});
        assert_eq!(fine(&lock(other)), None);
        let all = json!({"":{"overrides":{"a":{".":"1","b":"$b"}},"dependencies":{"z":""}}});
        assert!(fine(&lock(all)).is_some());
        assert!(fine(&lock(json!({"":{"dependencies":["git://x/a"]}}))).is_none());
    }
}
