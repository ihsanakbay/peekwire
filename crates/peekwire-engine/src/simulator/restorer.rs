//! Puts settings back when Peekwire quits, also when it crashes or is killed.

use std::{
    ffi::OsStr,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
};

use anyhow::Context;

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
        let _ = self.0.wait();
    }
}
