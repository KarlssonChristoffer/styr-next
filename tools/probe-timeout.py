"""Bound one Linux browser probe and reap its descendants, including detached browsers."""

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
    # Linux reparents orphaned grandchildren to this single-purpose supervisor.
    pr_set_child_subreaper = 36
    if ctypes.CDLL(None).prctl(pr_set_child_subreaper, 1, 0, 0, 0) != 0:
        raise RuntimeError("Cannot supervise browser descendants")
    timeout = int(os.environ.get("PROBE_TIMEOUT_SECONDS", "120"))
    if not 1 <= timeout <= 120:
        raise ValueError("Probe timeout must be between 1 and 120 seconds")
    child = subprocess.Popen(sys.argv[1:])
    try:
        return child.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        print(f"Browser probe timed out after {timeout}s", file=sys.stderr)
        return 124
    finally:
        child.kill()
        child.wait()
        reap_descendants()


if __name__ == "__main__":
    sys.exit(main())
