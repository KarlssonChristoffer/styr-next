"""Run one step, bound each browser probe and reap all descendants, including detached browsers."""

import ctypes
import os
from pathlib import Path
import signal
import subprocess
import sys
import time


def reap_descendants():
    # The direct child has been waited for. Every process adopted here belongs to
    # this invocation. Until we wait for a child its PID cannot be reassigned.
    deadline = time.monotonic() + 5
    while True:
        try:
            while os.waitpid(-1, os.WNOHANG)[0]:
                pass
        except ChildProcessError:
            return
        if time.monotonic() > deadline:
            raise RuntimeError("Browser descendants did not exit")
        for pid in Path("/proc/thread-self/children").read_text().split():
            os.kill(int(pid), signal.SIGKILL)
        time.sleep(0.02)


def main():
    # Only record the signal. An exception here could interrupt the cleanup below.
    stopped = []
    for number in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(number, lambda received, _: stopped.append(received))

    # Linux reparents orphaned grandchildren to this single-purpose supervisor
    # and sends it SIGTERM if its own parent dies, even from SIGKILL.
    pr_set_pdeathsig, pr_set_child_subreaper = 1, 36
    parent = os.getppid()
    libc = ctypes.CDLL(None)
    if libc.prctl(pr_set_child_subreaper, 1, 0, 0, 0) != 0 or libc.prctl(pr_set_pdeathsig, signal.SIGTERM, 0, 0, 0) != 0:
        raise RuntimeError("Cannot supervise browser descendants")
    if os.getppid() != parent:
        return 128 + signal.SIGTERM

    command = sys.argv[1:]
    deadline = None
    if command[0] == "--no-timeout":
        command = command[1:]
    else:
        timeout = int(os.environ.get("PROBE_TIMEOUT_SECONDS", "120"))
        if not 1 <= timeout <= 120:
            raise ValueError("Probe timeout must be between 1 and 120 seconds")
        deadline = time.monotonic() + timeout

    code = None
    child = subprocess.Popen(command)
    try:
        while code is None and not stopped:
            try:
                code = child.wait(timeout=0.05)
            except subprocess.TimeoutExpired:
                if deadline is not None and time.monotonic() >= deadline:
                    print(f"Browser probe timed out after {timeout}s", file=sys.stderr)
                    code = 124
    finally:
        child.kill()
        child.wait()
        reap_descendants()
    if stopped:
        return 128 + stopped[0]
    return 128 - code if code < 0 else code


if __name__ == "__main__":
    sys.exit(main())
