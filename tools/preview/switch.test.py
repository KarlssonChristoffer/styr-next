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
    def exercise(self, scenario, expected_status, versions, languages=("sv", "sv"),
                 verifiers=None, target=NEW, previous=f"ui-{OLD}", error=None):
        """Verifiers name the UI language they accept. Languages are those of the old and new release."""
        if verifiers is None:
            verifiers = {"verify.cjs": "sv"}
        with tempfile.TemporaryDirectory(prefix="hub-styr-switch-") as home:
            root = Path(home) / ".local/share/styr-preview"
            for name, language in ((previous, languages[0]), (f"ui-{NEW}", languages[1])):
                directory = root / name
                directory.mkdir(parents=True)
                (directory / "index.html").write_text(language + "\n")
            if previous.endswith("\n"):
                # The truncated name must also exist to expose silent normalization by readlink.
                normal = root / previous.rstrip("\n")
                normal.mkdir()
                (normal / "index.html").write_text("sv\n")
            for name, language in verifiers.items():
                if language is None:
                    (root / name).symlink_to("missing.cjs")
                else:
                    (root / name).write_text(language + "\n")
            current = root / "current"
            current.symlink_to(previous)
            # Keep every service, HTTP and browser command inside this private bin directory.
            commands = Path(home) / "bin"
            commands.mkdir()
            for name in ("readlink", "grep"):
                (commands / name).symlink_to(shutil.which(name))
            real = {f"REAL_{name.upper()}": shutil.which(name) or "" for name in ("rm", "ln", "mv")}
            for name, body in {
                "rm": 'case "$SCENARIO" in rm-denied|cleanup-denied) exit 77 ;; esac; exec "$REAL_RM" "$@"',
                "ln": """
case "$SCENARIO" in
    file|link)
        if test ! -f collision; then
            echo "$3" > collision
            if test "$SCENARIO" = file; then echo keep > "$3"; else "$REAL_LN" -s "$2" "$3"; fi
        fi ;;
esac
exec "$REAL_LN" "$@"
""",
                "mv": """
case "$SCENARIO" in
    cleanup-denied) exit 77 ;;
    replaced-link) "$REAL_LN" -sTf ui-33333333 "$2"; exit 77 ;;
    second-mv) if test -f events; then exit 77; fi ;;
esac
exec "$REAL_MV" "$@"
""",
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
echo "$1 $2 ${PREVIEW_TEST_PORT:-18741}" >> events
read -r expected < "$1" || exit 2
read -r served < current/index.html
test "$served" = "$expected" || exit 1
case "$2/$SCENARIO" in
    22222222/HUP|22222222/INT|22222222/TERM) kill -s "$SCENARIO" "$PPID" ;;
    22222222/foreign-current) "$REAL_LN" -sTf ui-33333333 current; exit 1 ;;
    22222222/rm-denied|22222222/second-mv|22222222/fail|*/both-fail) exit 1 ;;
    22222222/silent) exit 0 ;;
    22222222/wrong) set -- "$1" deadbeef ;;
esac
echo "chrome $2 OK"
echo "firefox $2 OK"
if test "$2/$SCENARIO" = 22222222/partial; then exit 0; fi
echo "webkit $2 OK"
if test "$2/$SCENARIO" = 22222222/late-failure; then exit 1; fi
""",
            }.items():
                command = commands / name
                command.write_text("#!/bin/sh\n" + body + "\n")
                command.chmod(0o700)

            result = subprocess.run(
                ["/bin/sh", SCRIPT, target],
                env={**real, "HOME": home, "PATH": str(commands), "SCENARIO": scenario,
                     "PREVIEW_TEST_PORT": "19999"},
                capture_output=True, text=True, timeout=10,
            )
            if error:
                self.assertEqual(result.returncode, expected_status, result.stderr)
                self.assertIn(error, result.stderr)
                self.assertEqual(os.readlink(current), previous)
                self.assertFalse((root / "events").exists(), "Nothing may run for an invalid release name")
                return
            chosen = {version: f"verify-{version}.cjs" if f"verify-{version}.cjs" in verifiers else "verify.cjs"
                      for version in versions}
            if scenario in ("file", "link"):
                collision = root / (root / "collision").read_text().strip()
                if scenario == "file":
                    self.assertEqual(collision.read_text(), "keep\n")
                else:
                    self.assertEqual(os.readlink(collision), f"ui-{NEW}")
            elif scenario == "replaced-link":
                self.assertEqual([os.readlink(p) for p in root.glob(".next-*")], ["ui-33333333"])
            elif scenario == "second-mv" and "Could not remove" in result.stderr:
                self.assertEqual([os.readlink(p) for p in root.glob(".restore-*")], [previous])
            elif scenario == "cleanup-denied":
                self.assertIn("Could not remove", result.stderr)
                self.assertEqual([os.readlink(p) for p in root.glob(".next-*")], [f"ui-{NEW}"])
            else:
                self.assertFalse(list(root.glob(".next-*")) + list(root.glob(".restore-*")))
            expected = "ui-33333333" if scenario == "foreign-current" else f"ui-{versions[-1]}"
            self.assertEqual(os.readlink(current), expected, result.stderr)
            self.assertEqual((root / "events").read_text().splitlines(), [
                line for version in versions for line in (
                    f"restart ui-{version}", "health http://127.0.0.1:18741/", f"{chosen[version]} {version} 18741",
                ) if not (scenario == "timeout" and version == NEW and line.startswith("verify"))
            ])
            self.assertEqual(result.returncode, expected_status, result.stderr)
            if scenario == "late-failure":
                self.assertIn(f"webkit {NEW} OK", result.stdout)
            if scenario in ("both-fail", "second-mv", "foreign-current"):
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
        self.exercise("both-fail", 2, [NEW, OLD])

    def test_denied_cleanup_does_not_prevent_recovery(self):
        with self.subTest(stage="verification"):
            self.exercise("rm-denied", 1, [NEW, OLD])
        with self.subTest(stage="move"):
            self.exercise("cleanup-denied", 1, [OLD])

    def test_failed_rollback_move_reports_failure(self):
        self.exercise("second-mv", 2, [NEW])

    def test_unowned_paths_are_preserved(self):
        for kind in ("file", "link", "replaced-link", "foreign-current"):
            with self.subTest(kind=kind):
                if kind == "foreign-current":
                    self.exercise(kind, 2, [NEW])
                else:
                    self.exercise(kind, 1, [OLD])

    def test_english_promotion_uses_its_own_verifier(self):
        self.exercise("ok", 0, [NEW], ("sv", "en"), {"verify.cjs": "sv", f"verify-{NEW}.cjs": "en"})

    def test_failed_english_promotion_restores_with_the_swedish_verifier(self):
        for name, verifiers in {
            "own": {"verify.cjs": "neither", f"verify-{OLD}.cjs": "sv", f"verify-{NEW}.cjs": "en"},
            "legacy": {"verify.cjs": "sv", f"verify-{NEW}.cjs": "en"},
        }.items():
            for scenario, status in (("fail", 1), ("timeout", 1), ("TERM", 143)):
                with self.subTest(swedish=name, scenario=scenario):
                    self.exercise(scenario, status, [NEW, OLD], ("sv", "en"), verifiers)

    def test_new_release_without_its_own_verifier_falls_back(self):
        verifiers = {"verify.cjs": "en", f"verify-{OLD}.cjs": "sv"}
        self.exercise("ok", 0, [NEW], ("sv", "en"), verifiers)
        self.exercise("fail", 1, [NEW, OLD], ("sv", "en"), verifiers)

    def test_broken_own_verifier_does_not_fall_back(self):
        self.exercise("ok", 1, [NEW, OLD], verifiers={"verify.cjs": "sv", f"verify-{NEW}.cjs": None})

    def test_requires_all_three_browser_results_for_the_requested_version(self):
        for scenario in ("silent", "partial", "wrong", "late-failure"):
            with self.subTest(scenario=scenario):
                self.exercise(scenario, 1, [NEW, OLD], ("sv", "en"),
                              {"verify.cjs": "sv", f"verify-{NEW}.cjs": "en"})

    def test_trailing_newline_in_current_is_rejected(self):
        self.exercise("ok", 1, [], previous=f"ui-{OLD}\n", error="current must point to ui-")

    def test_invalid_new_release_is_rejected(self):
        for target in ("2222222", "222222222", "2222222g", "ABCDEF12", "../22222", f"{NEW}\n{NEW}", "-2222222"):
            with self.subTest(target=target):
                self.exercise("ok", 1, [], target=target, error="Expected eight lowercase hex characters")

    def test_invalid_previous_release_is_rejected(self):
        for previous in ("old", "ui-1111111", "ui-1111111g", "ui-ABCDEF12", f"elsewhere/ui-{OLD}", f"ui-{OLD}\nx"):
            with self.subTest(previous=previous):
                self.exercise("ok", 1, [], previous=previous, error="current must point to ui-")


if __name__ == "__main__":
    unittest.main()
