# Preview Styr
<!-- för: agent -->
<!-- covers: tools/preview/ -->

This is a user-level preview of a reviewed desktop UI. No agent, real conversations, server credentials,
external font services or changes to the desktop build. Example answers are simulated in the tab.
Drafts can persist locally. Use only example input. Reset clears drafts and outgoing records scoped to the sample server, including pending edits in this tab and their recovery markers in the current history entry. It leaves unrelated history, other servers and records with no server identity alone. Pictures pinned for a possible duplicate tab also stay. The visible note beside Reset doubles as the button’s accessible description.

After preparing app/dist, run `node tools/preview/reset.test.cjs` from the repository root with the existing Playwright installation on NODE_PATH. This uses fresh browser contexts and local files without a listener.
Run `node tools/preview/decisions.test.cjs` the same way. It tries Allow once and Deny command and checks that missing, stale and repeated decisions cannot change the sample. Both the older preview route and v1/answer require the current question ID. The test also checks keyboard scrolling through long commands and permission rules and the visibility of numbered choices down to 320 × 300.
The same probe checks both ends of a long command while the buttons and message box stay visible on desktop and at 320, 390 and 430 pixels, including reduced heights.
In short landscape views with an open question, Jump to bottom appears as an arrow beside the conversation. The preview routes wheel movement over it to the conversation. The probe checks both directions, focus, click, Enter and Ctrl+End with the banner enlarged.
The small-screen toggle is for the preview only. This does not certify the desktop app.

## Promote one UI build

1. Confirm the full SHA on the intended PR, independent review and a completed successful workflow on that SHA
   including installer, both server jobs and the window. The macOS job may be skipped. Never build an arbitrary PR on a trusted host.
   Use an isolated, clean checkout and the committed npm lockfile. Run npm ci --prefix app and npm run build --prefix app.
2. Run python tools/preview/prepare.py app/dist SHORT_SHA using eight lowercase hex characters from that checkout.
   Stage only the resulting dist files in a new private ui-SHORT_SHA directory under ~/.local/share/styr-preview.
   Do not serve the repo, source maps, credentials or build logs. Keep the current release intact.
3. For first setup, copy serve.py and switch.sh to that private parent directory. For every release, copy verify.cjs
   from the same checkout there as verify-SHORT_SHA.cjs. Its expectations, such as the UI language, belong to that build.
   Point current at ui-SHORT_SHA using a relative symlink. Install styr-preview.service as a user unit and start it.
   Use the existing Playwright installation via NODE_PATH. Run node verify-SHORT_SHA.cjs SHORT_SHA in the parent directory.
   Before registering the protected workspace link, check for collisions, loopback binding, access controls and consent.
4. For updates, run the browser checks against a separate staged copy on workspace loopback before promotion.
   Set PREVIEW_TEST_PORT only for that staged check. Record the previous target of current and keep that directory.
   Run one switch at a time with sh switch.sh SHORT_SHA from the private parent with NODE_PATH set.
   The script checks the restarted service and the exact UI version on port 18741, overriding any staging port.
   It uses verify-SHORT_SHA.cjs for the version being checked, or verify.cjs for a legacy version without its own.
   Do not overwrite an existing verify.cjs while a legacy version may be restored. Keep the previous version's verifier.
   Both verifiers must exit successfully and print a separate line of the form `chrome SHORT_SHA OK` for each of
   `chrome`, `firefox` and `webkit`, using the exact version being checked. Check these lines on manual runs too.
   A missing result fails the switch even if Node exits successfully. A failed version-specific check never retries
   with the legacy verifier.
   The new version must be eight lowercase hex characters. The current link must point exactly to `ui-` followed
   by eight lowercase hex characters. Invalid names stop the switch before it changes the link.
   If the harness or server changes, preserve their previous files and test those changes separately first.
5. Verify the signed-out gateway shows sign-in, assets load, and the version label matches. Report the UI SHA and
   preview tooling SHA separately. If a candidate fails, keep serving the previous working build and report why.
   To retire, remove only this workspace link and disable the user unit. Never change host firewall rules.

## Rollback

A failed restart, health check or browser check, or a changed `current` link, triggers a switch back, restart
and browser verification of the previous UI. HUP, INT and TERM do the same, possibly after the current command
finishes. Losing the output, such as a closed pipe or terminal, does not stop recovery or change the exit status:

| Exit | Meaning |
| --- | --- |
| 0 | The new version is verified and `current` still points to it. |
| 1 | The promotion failed and the previous version was restored and verified, or the switch was refused before it changed anything. |
| 129, 130, 143 | HUP, INT or TERM interrupted the promotion. The previous version was restored and verified. |
| 2 | "Rollback failed". The previous version could not be confirmed. |

Recovery uses a separate temporary link. The script never removes a temporary path, because a matching name and
target do not prove who created it. After a failed move or an interruption, "Left temporary path" names any
`.next-*` or `.restore-*` path that remains. If the output was lost, look for them. Inspect each before removing
it by hand. The script leaves conflicting names and unexpected `current` targets alone. Keep the directory
private and run only one switch at a time. Nothing prevents another process from changing `current` between
the last check and the move, or after the script exits.

After an unconfirmed rollback, power loss or SIGKILL, check the current symlink and the version actually
served. If needed, point current back to the recorded directory in the private preview folder, restart only
the preview user unit and run PREVIEW_TEST_PORT=18741 node verify-OLD_SHA.cjs OLD_SHA with the previous eight characters.
Use verify.cjs instead only if that version has no verifier of its own.
Confirm the version label before reporting recovery. The script does not revert changes to the service or tools.

Run python3 tools/preview/switch.test.py on Linux. It uses a temporary HOME and substitutes the service manager,
HTTP client and browser command. No listener or installed preview is used. It runs every test with sh and again with bash.
