//! Puts settings back when Peekwire quits, also when it crashes or is killed.

use std::{
    ffi::OsStr,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::Context;

/// How long the script may take. One that hangs, such as on an emulator that does not answer, would
/// keep the user from disconnecting and from quitting.
const MAX_RUN_TIME: Duration = Duration::from_secs(15);

/// Runs a script when it is dropped.
///
/// A separate process does that, once the pipe to it closes. The pipe also closes when Peekwire
/// crashes or is killed, which would otherwise leave devices without a working connection.
pub struct Restorer(Child);

impl Restorer {
    /// The first of `args` is `$0` in the script.
    pub fn new(
        script: &str,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
    ) -> anyhow::Result<Self> {
        Command::new("/bin/sh")
            .args(["-c", &format!("cat > /dev/null\n{script}")])
            .args(args)
            .stdin(Stdio::piped())
            // Ctrl+C in the terminal must not stop it together with Peekwire.
            .process_group(0)
            .spawn()
            .map(Self)
            .context("could not start the process that restores the settings")
    }
}

impl Drop for Restorer {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let started = Instant::now();
        while let Ok(None) = self.0.try_wait() {
            if started.elapsed() > MAX_RUN_TIME {
                // SAFETY: only sends a signal, to the group that the script has to itself.
                unsafe { libc::kill(-(self.0.id() as libc::pid_t), libc::SIGKILL) };
                let _ = self.0.wait();
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}
