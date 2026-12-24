//! A Windows job for one agent making a separate copy. Keep it after the agent exits: a worker it started may
//! still be writing there. A PID or a snapshot of the current process tree cannot identify an orphaned grandchild.
use anyhow::{Context, Result, ensure};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use tokio::process::{Child, Command};
use tokio::sync::watch;
use win32job::Job;

pub(crate) const STILL_RUNS: &str = "The previous agent may still be running. Wait until it has ended and send again.";

pub(crate) struct CopyJob {
    job: Job,
    ended: watch::Receiver<bool>,
}

impl CopyJob {
    pub fn spawn(cmd: &mut Command, ended: watch::Receiver<bool>) -> Result<(Child, Self)> {
        const CREATE_SUSPENDED: u32 = 4;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let job = Job::create()?;
        let mut info = job.query_extended_limit_info()?;
        info.limit_kill_on_job_close();
        job.set_extended_limit_info(&info)?;
        // Assignment after a normal spawn races the first worker. No agent code runs until assignment succeeds.
        let mut child = cmd.creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW).spawn()?;
        if let Err(e) = attach(&mut child, &job) {
            child.start_kill().ok();
            tokio::spawn(async move { child.wait().await.ok() });
            return Err(e.context("Styr could not track the agent making the separate copy."));
        }
        Ok((child, Self { job, ended }))
    }

    pub fn active(&self) -> Result<bool> {
        Ok(self.job.query_basic_and_io_accounting_info()?.active_processes != 0)
    }

    /// After init, background tools may outlive the agent. Only the agent needs to finish before we resume.
    pub async fn wait_for_agent(&self) -> Result<()> {
        let mut ended = self.ended.clone();
        tokio::time::timeout(crate::copy::ENDING, ended.wait_for(|done| *done)).await.context(STILL_RUNS)?.context(STILL_RUNS)?;
        Ok(())
    }

    pub fn stop(&self) {
        // SAFETY: this live, private job contains only our agent and its descendants. Never target a recycled PID.
        unsafe { TerminateJobObject(self.job.handle() as RawHandle, 1) };
    }
}

// Stable Rust exposes the child process handle but not the primary thread handle. Look up only the initial thread of
// the still-suspended child. Check the opened handle's owner and the original process again before resuming.
fn attach(child: &mut Child, job: &Job) -> Result<()> {
    const SNAP_THREADS: u32 = 4;
    const QUERY_AND_RESUME: u32 = 0x0800 | 2;
    let pid = child.id().context("No agent process ID")?;
    job.assign_process(child.raw_handle().context("No agent process handle")? as isize)?;
    let mut entry = ThreadEntry { size: size_of::<ThreadEntry>() as u32, ..Default::default() };
    // SAFETY: both owned handles come from successful Win32 calls. The snapshot writes a sized THREADENTRY32.
    // The thread handle stays open through the identity check and resume. No thread of another process is resumed.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(SNAP_THREADS, 0);
        if snapshot as isize == -1 {
            return Err(io::Error::last_os_error().into());
        }
        let snapshot = OwnedHandle::from_raw_handle(snapshot);
        let mut more = Thread32First(snapshot.as_raw_handle(), &mut entry);
        while more != 0 && entry.owner != pid {
            more = Thread32Next(snapshot.as_raw_handle(), &mut entry);
        }
        ensure!(more != 0, "No initial thread for the agent");
        let thread = OpenThread(QUERY_AND_RESUME, 0, entry.id);
        if thread.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let thread = OwnedHandle::from_raw_handle(thread);
        ensure!(GetProcessIdOfThread(thread.as_raw_handle()) == pid && child.try_wait()?.is_none(), "The agent exited during startup");
        ensure!(ResumeThread(thread.as_raw_handle()) == 1, "Could not start the agent's initial thread");
    }
    Ok(())
}

#[repr(C)]
#[derive(Default)]
struct ThreadEntry {
    size: u32,
    usage: u32,
    id: u32,
    owner: u32,
    priority: i32,
    delta: i32,
    flags: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> RawHandle;
    fn Thread32First(snapshot: RawHandle, entry: *mut ThreadEntry) -> i32;
    fn Thread32Next(snapshot: RawHandle, entry: *mut ThreadEntry) -> i32;
    fn OpenThread(access: u32, inherit: i32, id: u32) -> RawHandle;
    fn GetProcessIdOfThread(thread: RawHandle) -> u32;
    fn ResumeThread(thread: RawHandle) -> u32;
    fn TerminateJobObject(job: RawHandle, code: u32) -> i32;
}
