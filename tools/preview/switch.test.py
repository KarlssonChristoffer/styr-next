"""Exercise switch.sh with a private HOME and no real service, HTTP or browser commands."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().with_name("switch.sh")
OLD, NEW = "11111111", "22222222"


# Temporary paths that must survive, by scenario. The script reports them and never removes any.
LEFT = {
    "file": {".next": "keep"},
    "link": {".next": f"ui-{NEW}"},
    "early-foreign": {".next": f"ui-{NEW}"},
    "link-TERM": {".next": f"ui-{NEW}"},
    "replaced-link": {".next": "ui-33333333"},
    "first-mv": {".next": f"ui-{NEW}"},
    "second-mv": {".restore": f"ui-{OLD}"},
    "restore-link": {".restore": f"ui-{OLD}"},
    **{f"ln-{signal}": {".next": f"ui-{NEW}"} for signal in ("HUP", "INT", "TERM")},
}


class SwitchTest(unittest.TestCase):
    shell = ("/bin/sh",)

    def run_switch(self, target, env, output):
        command = [*self.shell, SCRIPT, target]
        options = {"env": env, "timeout": 10, "text": True}
        if output is None:
            return subprocess.run(command, capture_output=True, **options)
        if output == "closed":
            wrapper = ["/bin/sh", "-c", 'exec "$@" >&- 2>&-', "sh"]
            return subprocess.run(wrapper + command, **options)
        if output == "full":
            with open("/dev/full", "w") as sink:
                return subprocess.run(command, stdout=sink, stderr=sink, **options)
        reader, writer = os.pipe()
        os.close(reader)
        try:
            return subprocess.run(command, stdout=writer, stderr=writer, **options)
        finally:
            os.close(writer)

    def exercise(self, scenario, expected_status, versions, languages=("sv", "sv"),
                 verifiers=None, target=NEW, previous=f"ui-{OLD}", error=None, output=None):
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
            real = {f"REAL_{name.upper()}": shutil.which(name) for name in ("ln", "mv")}
            for name, body in {
                "rm": 'echo "$*" >> removed; exit 77',
                "ln": """
case "$SCENARIO/$3" in
    file/.next-*) echo keep > "$3" ;;
    link/.next-*|link-TERM/.next-*|restore-link/.restore-*) "$REAL_LN" -s "$2" "$3" ;;
esac
result=0
"$REAL_LN" "$@" || result=$?
if test "$SCENARIO" = early-foreign; then "$REAL_LN" -sTf ui-33333333 current; fi
case "$SCENARIO/$3" in ln-*/.next-*|link-TERM/.next-*) kill -s "${SCENARIO#*-}" "$PPID" ;; esac
exit "$result"
""",
                "mv": """
case "$SCENARIO/$2" in
    first-mv/.next-*|second-mv/.restore-*) exit 77 ;;
    replaced-link/.next-*) "$REAL_LN" -sTf ui-33333333 "$2"; exit 77 ;;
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
    22222222/second-mv|22222222/restore-link|22222222/rollback-foreign|22222222/rollback-TERM|22222222/fail|*/both-fail) exit 1 ;;
    11111111/rollback-TERM) kill -s TERM "$PPID" ;;
    22222222/late-foreign|11111111/rollback-foreign) "$REAL_LN" -sTf ui-33333333 current ;;
    22222222/reverted) "$REAL_LN" -sTf ui-11111111 current ;;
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

            result = self.run_switch(target, {
                **real, "HOME": home, "PATH": str(commands), "SCENARIO": scenario, "PREVIEW_TEST_PORT": "19999",
            }, output)
            self.assertFalse((root / "removed").exists(), "The script may never remove a path")
            if error:
                self.assertEqual(result.returncode, expected_status, result.stderr)
                self.assertIn(error, result.stderr)
                self.assertEqual(os.readlink(current), previous)
                self.assertFalse((root / "events").exists(), "Nothing may run for an invalid release name")
                return
            chosen = {version: f"verify-{version}.cjs" if f"verify-{version}.cjs" in verifiers else "verify.cjs"
                      for version in versions}
            left = {path.name.split("-")[0]: os.readlink(path) if path.is_symlink() else path.read_text().strip()
                    for path in (*root.glob(".next-*"), *root.glob(".restore-*"))}
            self.assertEqual(left, LEFT.get(scenario, {}))
            expected = "ui-33333333" if "foreign" in scenario else f"ui-{versions[-1]}"
            self.assertEqual(os.readlink(current), expected, result.stderr)
            events = root / "events"
            self.assertEqual(events.read_text().splitlines() if events.exists() else [], [
                line for version in versions for line in (
                    f"restart ui-{version}", "health http://127.0.0.1:18741/", f"{chosen[version]} {version} 18741",
                ) if not (scenario == "timeout" and version == NEW and line.startswith("verify"))
            ])
            self.assertEqual(result.returncode, expected_status, result.stderr)
            if output:
                return  # Nobody can read the messages. Status, links and events above must still be right.
            self.assertEqual(result.stderr.count("Left temporary path"), len(left), result.stderr)
            for name in left:
                self.assertIn(f"Left temporary path {name}-", result.stderr)
            if scenario == "late-failure":
                self.assertIn(f"webkit {NEW} OK", result.stdout)
            if expected_status == 2:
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

    def test_signal_does_not_interrupt_recovery(self):
        self.exercise("rollback-TERM", 1, [NEW, OLD])

    def test_health_timeout_restores_without_checking_broken_page(self):
        self.exercise("timeout", 1, [NEW, OLD])

    def test_failed_verification(self):
        self.exercise("fail", 1, [NEW, OLD])

    def test_failed_rollback_is_reported(self):
        self.exercise("both-fail", 2, [NEW, OLD])

    def test_failed_move_is_recovered_or_reported(self):
        self.exercise("first-mv", 1, [OLD])
        self.exercise("second-mv", 2, [NEW])

    def test_unowned_paths_are_preserved(self):
        for scenario, status, versions in (
            ("file", 1, [OLD]), ("link", 1, [OLD]), ("link-TERM", 143, [OLD]),
            ("replaced-link", 1, [OLD]), ("restore-link", 2, [NEW]),
        ):
            with self.subTest(scenario=scenario):
                self.exercise(scenario, status, versions)

    def test_signal_while_creating_link_reports_what_is_left(self):
        for name, code in (("HUP", 129), ("INT", 130), ("TERM", 143)):
            with self.subTest(signal=name):
                self.exercise(f"ln-{name}", code, [OLD])

    def test_changed_current_is_never_reported_as_verified(self):
        for scenario, status, versions in (
            ("early-foreign", 2, []), ("foreign-current", 2, [NEW]), ("late-foreign", 2, [NEW]),
            ("rollback-foreign", 2, [NEW, OLD]), ("reverted", 1, [NEW, OLD]),
        ):
            with self.subTest(scenario=scenario):
                self.exercise(scenario, status, versions)

    def test_lost_output_changes_neither_recovery_nor_status(self):
        for output in ("pipe", "full", "closed"):
            for scenario, status, versions in (
                ("ok", 0, [NEW]), ("fail", 1, [NEW, OLD]), ("partial", 1, [NEW, OLD]), ("HUP", 129, [NEW, OLD]),
                ("first-mv", 1, [OLD]), ("second-mv", 2, [NEW]), ("both-fail", 2, [NEW, OLD]),
            ):
                with self.subTest(output=output, scenario=scenario):
                    self.exercise(scenario, status, versions, output=output)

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
        for target in ("", "2222222", "222222222", "2222222g", "ABCDEF12", "../22222", f"{NEW}\n{NEW}", "-2222222"):
            with self.subTest(target=target):
                self.exercise("ok", 1, [], target=target, error="Expected eight lowercase hex characters")

    def test_invalid_previous_release_is_rejected(self):
        for previous in ("old", "ui-1111111", "ui-1111111g", "ui-ABCDEF12", f"elsewhere/ui-{OLD}", f"ui-{OLD}\nx"):
            with self.subTest(previous=previous):
                self.exercise("ok", 1, [], previous=previous, error="current must point to ui-")


@unittest.skipUnless(shutil.which("bash"), "bash is not installed")
class BashSwitchTest(SwitchTest):
    """Repeat everything where sh is bash. /bin/sh is dash on Debian and Ubuntu."""
    shell = (shutil.which("bash"), "--posix")


if __name__ == "__main__":
    unittest.main()
