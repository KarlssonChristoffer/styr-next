"""Exercise switch.sh with a private HOME and no real service, HTTP or browser commands."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("switch.sh")
OLD, NEW = "11111111", "22222222"


class SwitchTest(unittest.TestCase):
    def exercise(self, scenario, expected_status, versions):
        with tempfile.TemporaryDirectory(prefix="hub-styr-switch-") as home:
            root = Path(home) / ".local/share/styr-preview"
            for version in (OLD, NEW):
                directory = root / f"ui-{version}"
                directory.mkdir(parents=True)
                (directory / "index.html").touch()
            current = root / "current"
            current.symlink_to(f"ui-{OLD}")
            # Only filesystem tools and our three stand-ins can be found on PATH.
            commands = Path(home) / "bin"
            commands.mkdir()
            for name in ("ln", "mv", "grep", "readlink", "rm"):
                (commands / name).symlink_to(shutil.which(name))
            for name, body in {
                "systemctl": 'test "$*" = "--user restart styr-preview" && echo "restart $(readlink current)" >> events',
                "curl": """
echo "health ${*##* }" >> events
if test "$SCENARIO" = timeout && test "$(readlink current)" = ui-22222222; then
    case " $* " in
        *" --max-time 5 "*) exit 28 ;;
    esac
fi
""",
                "node": """
test "$1" = verify.cjs || exit 2
echo "verify $2 ${PREVIEW_TEST_PORT:-18741}" >> events
case "$2/$SCENARIO" in
    22222222/HUP|22222222/INT|22222222/TERM) kill -s "$SCENARIO" "$PPID" ;;
    22222222/fail|*/both-fail) exit 1 ;;
esac
""",
            }.items():
                command = commands / name
                command.write_text("#!/bin/sh\n" + body + "\n")
                command.chmod(0o700)

            result = subprocess.run(
                ["/bin/sh", SCRIPT, NEW],
                env={"HOME": home, "PATH": str(commands), "SCENARIO": scenario,
                     "PREVIEW_TEST_PORT": "19999"},
                capture_output=True, text=True, timeout=10,
            )
            self.assertEqual(os.readlink(current), f"ui-{versions[-1]}")
            self.assertEqual((root / "events").read_text().splitlines(), [
                line for version in versions for line in (
                    f"restart ui-{version}", "health http://127.0.0.1:18741/", f"verify {version} 18741",
                ) if not (scenario == "timeout" and version == NEW and line.startswith("verify"))
            ])
            self.assertEqual(result.returncode, expected_status, result.stderr)
            if scenario == "both-fail":
                self.assertIn("Rollback failed", result.stderr)
                self.assertNotIn("Restored and verified", result.stderr)
            elif expected_status:
                self.assertIn(f"Restored and verified ui-{OLD}", result.stderr)

    def test_staged_port_is_ignored(self):
        self.exercise("stale-port", 0, [NEW])

    def test_interrupted_verification(self):
        for name, code in (("HUP", 129), ("INT", 130), ("TERM", 143)):
            with self.subTest(signal=name):
                self.exercise(name, code, [NEW, OLD])

    def test_health_timeout_restores_without_checking_broken_page(self):
        self.exercise("timeout", 1, [NEW, OLD])

    def test_failed_verification(self):
        self.exercise("fail", 1, [NEW, OLD])

    def test_failed_rollback_is_reported(self):
        self.exercise("both-fail", 1, [NEW, OLD])


if __name__ == "__main__":
    unittest.main()
