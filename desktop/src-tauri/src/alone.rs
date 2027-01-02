//! Only one Spool is open for a person. Another one that they open calls it to the front and
//! ends. Two would write the same notes, and each would show its own icon. A Mac sees to that
//! by itself.
use std::{
    fs::{self, File, TryLockError},
    io,
    path::Path,
    thread,
    time::{Duration, Instant},
};

/// Whoever is open holds the lock on it, and no crash can leave that behind.
const HELD: &str = "open.lock";
/// It lies there until the open one has seen it.
const CALL: &str = "open.call";

/// What makes this the only one, as long as it is kept. Nothing if another one came to the front.
pub fn only(data: &Path, patience: Duration) -> io::Result<Option<File>> {
    fs::create_dir_all(data)?;
    let file = File::options()
        .create(true)
        .append(true)
        .open(data.join(HELD))?;
    let call = data.join(CALL);
    let began = Instant::now();
    let mut calls = false;
    loop {
        match file.try_lock() {
            Ok(()) => {
                let _ = fs::remove_file(call);
                return Ok(Some(file));
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(error)) => return Err(error),
        }
        if !calls {
            fs::write(&call, "")?;
            calls = true;
        } else if !call.exists() {
            return Ok(None);
        } else if began.elapsed() >= patience {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Whether another one was opened since the last look.
pub fn called(data: &Path) -> bool {
    fs::remove_file(data.join(CALL)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_one_calls_the_first_and_ends() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("app");
        let long = Duration::from_secs(30);
        let first = only(&data, long).unwrap();
        assert!(first.is_some() && !called(&data));
        thread::scope(|scope| {
            let second = scope.spawn(|| only(&data, long).unwrap().is_none());
            while !called(&data) {
                thread::sleep(Duration::from_millis(5));
            }
            assert!(second.join().unwrap());
        });
        // One that hangs keeps nobody from their work.
        let soon = Duration::from_millis(60);
        assert_eq!(
            only(&data, soon).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        // One that ends meanwhile leaves its place.
        thread::scope(|scope| {
            let next = scope.spawn(|| only(&data, long).unwrap().is_some());
            thread::sleep(Duration::from_millis(100));
            drop(first);
            assert!(next.join().unwrap());
        });
        assert!(!called(&data));
    }
}
