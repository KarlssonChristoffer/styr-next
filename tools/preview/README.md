# Förhandsvisa Styr
<!-- för: agent -->
<!-- covers: tools/preview/ -->

This is a user-level preview of a reviewed desktop UI. No agent, real conversations, server credentials,
external font services or changes to the desktop build. Example answers are simulated in the tab.
Drafts can persist locally. Use only example input. Reset clears storage on this dedicated origin.
The small-screen toggle is for the preview only. This does not certify the desktop app.

## Promote one UI build

1. Confirm the full SHA on the intended PR, independent review and a completed successful workflow on that SHA
   including installer, macOS, both server jobs and the window. Never build an arbitrary PR on a trusted host.
   Use an isolated, clean checkout and the committed npm lockfile. Run npm ci --prefix app and npm run build --prefix app.
2. Run python tools/preview/prepare.py app/dist SHORT_SHA using eight lowercase hex characters from that checkout.
   Stage only the resulting dist files in a new private ui-SHORT_SHA directory under ~/.local/share/styr-preview.
   Do not serve the repo, source maps, credentials or build logs. Keep the current release intact.
3. For first setup, copy serve.py, switch.sh and verify.cjs to that private parent directory.
   Point current at the version directory. Install styr-preview.service as a user unit and start it.
   Use the existing Playwright installation via NODE_PATH. Run node verify.cjs SHORT_SHA in the parent directory.
   Before registering the protected workspace link, check for collisions, loopback binding, access controls and consent.
4. For updates, run the browser checks against a separate staged copy on workspace loopback before promotion.
   Run sh switch.sh SHORT_SHA from the private parent with NODE_PATH set. It restarts the user unit,
   tests the exact version and restores the previous target on failure. Keep the previous directory for manual rollback.
   If the harness or server changes, preserve their previous files and test those changes separately first.
5. Verify the signed-out gateway shows sign-in, assets load, and the version label matches. Report the UI SHA and
   preview tooling SHA separately. If a candidate fails, keep serving the previous working build and report why.
   To retire, remove only this workspace link and disable the user unit. Never change host firewall rules.
