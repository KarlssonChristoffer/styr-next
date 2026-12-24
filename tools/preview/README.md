# Preview Styr
<!-- för: agent -->
<!-- covers: tools/preview/ -->

This is a user-level preview of a reviewed desktop UI. No agent, real conversations, server credentials,
external font services or changes to the desktop build. Example answers are simulated in the tab.
Drafts can persist locally. Use only example input. Reset clears drafts and outgoing records scoped to the sample server, including pending edits in this tab. It leaves unrelated storage and records with no server identity alone.

After preparing app/dist, run `node tools/preview/reset.test.cjs` from the repository root with the existing Playwright installation on NODE_PATH. This uses fresh browser contexts and local files without a listener.
The small-screen toggle is for the preview only. This does not certify the desktop app.

## Promote one UI build

1. Confirm the full SHA on the intended PR, independent review and a completed successful workflow on that SHA
   including installer, macOS, both server jobs and the window. Never build an arbitrary PR on a trusted host.
   Use an isolated, clean checkout and the committed npm lockfile. Run npm ci --prefix app and npm run build --prefix app.
2. Run python tools/preview/prepare.py app/dist SHORT_SHA using eight lowercase hex characters from that checkout.
   Stage only the resulting dist files in a new private ui-SHORT_SHA directory under ~/.local/share/styr-preview.
   Do not serve the repo, source maps, credentials or build logs. Keep the current release intact.
3. For first setup, copy serve.py, switch.sh and verify.cjs to that private parent directory.
   Point current at ui-SHORT_SHA using a relative symlink. Install styr-preview.service as a user unit and start it.
   Use the existing Playwright installation via NODE_PATH. Run node verify.cjs SHORT_SHA in the parent directory.
   Before registering the protected workspace link, check for collisions, loopback binding, access controls and consent.
4. For updates, run the browser checks against a separate staged copy on workspace loopback before promotion.
   Set PREVIEW_TEST_PORT only for that staged check. Record the previous target of current and keep that directory.
   Run one switch at a time with sh switch.sh SHORT_SHA from the private parent with NODE_PATH set.
   The script checks the restarted service and the exact UI version on port 18741, overriding any staging port.
   If the harness or server changes, preserve their previous files and test those changes separately first.
5. Verify the signed-out gateway shows sign-in, assets load, and the version label matches. Report the UI SHA and
   preview tooling SHA separately. If a candidate fails, keep serving the previous working build and report why.
   To retire, remove only this workspace link and disable the user unit. Never change host firewall rules.

## Rollback

A failed restart, health check or browser check triggers a switch back, restart and browser verification of
the previous UI. HUP, INT and TERM do the same, possibly after the current command finishes. A failed
promotion still exits nonzero after successful recovery. Look for "Restored and verified" with the previous
version. "Rollback failed" means the previous version could not be confirmed.

After an unconfirmed rollback, power loss or SIGKILL, check the current symlink and the version actually
served. If needed, point current back to the recorded directory in the private preview folder, restart only
the preview user unit and run PREVIEW_TEST_PORT=18741 node verify.cjs OLD_SHA with the previous eight digits.
Confirm the version label before reporting recovery. The script does not revert changes to the service or tools.

Run python3 tools/preview/switch.test.py on Linux. It uses a temporary HOME and substitutes the service manager,
HTTP client and browser command. No listener or installed preview is used.
