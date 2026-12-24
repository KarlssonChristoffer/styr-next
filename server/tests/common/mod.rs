//! Starts the whole program for a test, and ends it with the test.

/// `styrd`, ready to be given its folders and started. It ends when it is dropped, and on Linux also when the test is killed or
/// terminated, which runs no destructors. Its fake agents lose their input when it goes, and then end by themselves.
///
/// Start it from the test itself, not from a task on another thread. See `end_with_us`.
pub fn styrd() -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_styrd"));
    cmd.kill_on_drop(true);
    #[cfg(target_os = "linux")]
    end_with_us(cmd.as_std_mut());
    cmd
}

/// Linux kills it when the thread that starts it ends, which is also how a killed process ends.
#[cfg(target_os = "linux")]
pub fn end_with_us(cmd: &mut std::process::Command) {
    use std::os::unix::process::{CommandExt, parent_id};
    const PR_SET_PDEATHSIG: i32 = 1;
    const SIGKILL: std::ffi::c_ulong = 9;
    const ESRCH: i32 = 3;
    unsafe extern "C" {
        fn prctl(option: i32, ...) -> i32;
    }
    let us = std::process::id();
    let ask = move || {
        // SAFETY: this option takes one number and touches no memory.
        if unsafe { prctl(PR_SET_PDEATHSIG, SIGKILL) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // We may have ended before it asked. Then no signal comes.
        if parent_id() == us { Ok(()) } else { Err(std::io::Error::from_raw_os_error(ESRCH)) }
    };
    // SAFETY: between fork and exec it only makes two system calls. It takes no lock and allocates nothing.
    unsafe { cmd.pre_exec(ask) };
}
