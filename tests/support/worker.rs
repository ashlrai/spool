//! How the engine starts a stand-in worker written in Python.
use serde_json::{Value, json};
use std::path::Path;

/// More than half of all starts only ask whether a worker is ready, and a
/// shell says so in a fifth of the time Python takes. `NAME.offline` beside
/// the script means it is not. Once a file `probes` is there, each worker that
/// is asked is noted in it.
const READY: &str = r#"case " $* " in *" --probe "*)
    here=${0%/*}
    [ ! -e "$here/probes" ] || echo "$1" >> "$here/probes"
    if [ -e "$here/$1.offline" ]; then set unavailable worker_unavailable; else set available worker_ready; fi
    echo "{\"version\":1,\"state\":\"$1\",\"evidence\":\"$2\"}"
    exit;;
esac
exec python3 -I -S "$0" "$@""#;

/// The first argument is the worker's name. On Windows the script has to
/// answer for itself.
pub fn command(script: &Path, args: &[&str]) -> Value {
    let mut command = if cfg!(windows) {
        json!(["python", "-I", "-S", script])
    } else {
        json!(["sh", "-c", READY, script])
    };
    let argv = command.as_array_mut().unwrap();
    argv.extend(args.iter().map(|a| json!(a)));
    command
}
