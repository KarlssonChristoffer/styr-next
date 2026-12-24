# Styr's dependencies on Windows
<!-- för: Christoffer -->
<!-- covers: Cargo.toml, Cargo.lock, server/Cargo.toml, shell/Cargo.toml, server/src/, server/tests/, shell/src/, shell/build.rs, app/package.json, app/package-lock.json, app/src/, app/vite.config.ts, app/tsconfig.json, build.sh -->

<a name="beroenden-i-styr-på-windows"></a>

## Current totals after leaving out Tauri's asset compression

**The programs now have 186 ordinary external Rust package versions on Windows x64, down from 190.** Another 89 are added only for
building and 10 only for testing. The total is 285, down from 289. The npm side is unchanged at 71 package versions for Windows x64.

The table compares [8ef657fa](https://github.com/KarlssonChristoffer/styr-next/tree/8ef657fa61f207cdf695390c7827944f6947916b) (before)
with [3939250c](https://github.com/KarlssonChristoffer/styr-next/tree/3939250ca768c0ee5b8e5c7d701500f93420ff7a) (after), both from
24 December 2026.

| External Rust packages, Windows x64 | Before | After |
|---|---:|---:|
| Ordinary | 190 | 186 |
| Added for building | 89 | 89 |
| Added for testing | 10 | 10 |
| **Total** | **289** | **285** |
| Shell alone, ordinary | 141 | 137 |
| External entries in Cargo.lock | 485 | 481 |

Tauri's default feature `compression` packs the window's files with Brotli inside the program and unpacks them when they are read.
`shell/Cargo.toml` now lists Tauri's other default features by name and leaves that one out. `brotli`, `brotli-decompressor`,
`alloc-stdlib` and `alloc-no-stdlib` are gone from the program, the build and the lockfile, also on macOS and Linux. No version changed.
The package tests and the Windows shell test stop on every Tauri version change, even if the defaults stayed the same. The package
tests also stop if Tauri is declared twice or gets features from a `[features]` section. They read what the manifests declare, not
features that another package turns on. Before updating the reviewed
version in `shell/src/main.rs`, compare `features.default` for `tauri` in `cargo metadata --locked --format-version 1` with
`shell/Cargo.toml` and `tests/package.test.mjs`. Only `compression` should be missing.

**The cost is a slightly larger program.** The window's files are about 0.6 MB. The Linux release build of `styr` grew from 11,135,144 to
11,260,456 bytes, about 1 percent. Compressed with xz it shrank from 2,871,236 to 2,778,604 bytes. The Windows installer was not measured.

The real window was run on Linux before and after with a pretend agent, and looked the same. For Windows x64 with MSVC the shell was only
type-checked, from Linux. The installer has not been built and the window has not been run on Windows or macOS.

The count was made on Linux, where the build row comes out as 86. `vswhom`, `vswhom-sys` and `winreg` are added when the build runs on
Windows and are included in the table.

<a name="current-totals-after-moving-futures-to-the-tests"></a>

## Earlier result: futures moved to the tests, aac14d72

**At aac14d72, the programs had 190 ordinary external Rust package versions on Windows x64, down from 194.** Another 89 were added only for
building and 10 only for testing. The total was still 289, because the tests kept using `futures`. The npm side was unchanged at 71
package versions for Windows x64.

The table compares [9951ba0e](https://github.com/KarlssonChristoffer/styr-next/tree/9951ba0e4f624af75b95a5a63e576c34b5550033) (before)
with [aac14d72](https://github.com/KarlssonChristoffer/styr-next/tree/aac14d725315080838b4852c63f7c903be94870e) (after), both from
24 December 2026.

| External Rust packages, Windows x64 | Before | After |
|---|---:|---:|
| Ordinary | 194 | 190 |
| Added for building | 90 | 89 |
| Added for testing | 5 | 10 |
| **Total** | **289** | **289** |
| Server alone, ordinary | 95 | 91 |
| Server alone, ordinary and procedural macros | 107 | 102 |
| External entries in Cargo.lock | 485 | 485 |

The server's code only used the type `BoxFuture`. `server/src/claude.rs` now writes it with the standard library's Pin, Box, Future and Send.
Five packages moved from the programs to the tests: `futures`, `futures-channel`, `futures-executor`, `futures-io` and the procedural macro
`futures-macro`. Axum still brings in `futures-core`, `futures-sink`, `futures-task` and `futures-util`. The shell's own tree is unchanged.

The count was made on Linux, where the build row comes out as 87 before and 86 after. `vswhom`, `vswhom-sys` and `winreg` are added when the
build runs on Windows and are included in the table. The locked server tests and Clippy passed on Linux. This change has not been built or
tested on Windows, and its effect on file size and build time was not measured.

<a name="uppdatering-av-win32job-till-210"></a>

## Earlier result: win32job 2.1.0, 1a13e8fa

**At 1a13e8fa, Styr had 289 external Rust package versions on Windows x64, down from 298.** Of these, 194 were ordinary dependencies of the
programs, 90 were added only for building and 5 only for testing. The npm side was unchanged at 71 package versions for Windows x64.

The table compares [20beb636](https://github.com/KarlssonChristoffer/styr-next/tree/20beb6362d9b736246678039cf061f2e7ae9bbf2) (before)
with [1a13e8fa](https://github.com/KarlssonChristoffer/styr-next/tree/1a13e8fad8ef4d835b4fb3e692390d4407b978eb) (after), both from
24 December 2026.

| External Rust packages, Windows x64 | Before | After |
|---|---:|---:|
| Ordinary | 203 | 194 |
| Added for building | 90 | 90 |
| Added for testing | 5 | 5 |
| **Total** | **298** | **289** |
| External entries in Cargo.lock | 494 | 485 |

`win32job` 2.0.3 was the only package pulling in the older `windows` 0.61 family. Version 2.1.0 uses 0.62, which Tauri already brings in.
The only dependency file that changed is Cargo.lock. Nine entries disappeared: `windows` 0.61.3, `windows-collections` 0.2.0,
`windows-core` 0.61.2, `windows-future` 0.2.1, `windows-link` 0.1.3, `windows-numerics` 0.2.0, `windows-result` 0.3.4,
`windows-strings` 0.4.2 and `windows-threading` 0.1.0.

The count was made on Linux, where the build row comes out as 87. `vswhom`, `vswhom-sys` and `winreg` are added when the build runs on
Windows and are included in the table.

**Checked on Windows.** All eight interruption tests across the old and new versions passed. When the test server stopped,
the test agent and its child processes exited. An unrelated control process kept running.

## What is shipped and what is only used to build

The installer delivers Styr's window and server. Users do not install the build tools or test packages separately.

| Group | Role | Part of the installed product? |
|---|---|---|
| 186 ordinary Rust packages | Compiled as dependencies of the server and the window's native shell | Yes, for the code the linker keeps |
| 89 Rust packages added for building, including procedural macros | Run or used while the programs are compiled | Not as separate packages, though they can generate code or resources that are |
| 10 Rust packages added for testing | Used only by the server tests | No |
| 71 npm packages | Build and check the window | Only what Vite puts in the finished window |

**The npm labels do not show what is shipped.** Svelte is declared as a development tool, but its code runs in the window.
`@types/trusted-types` comes under `dependencies` but contains only type definitions. In a build of 1a13e8fa, the source map listed code from seven
npm packages: `svelte`, `marked`, `dompurify`, `highlight.js`, `@tauri-apps/api`, `@tauri-apps/plugin-dialog` and
`@tauri-apps/plugin-notification`. The font files come from two more, `@fontsource-variable/geist` and `@fontsource-variable/geist-mono`.
Vite, TypeScript, Vitest, svelte-check and the Tauri CLI are tools and are not delivered as packages.

The counts say nothing about the size of the installer.

<a name="utfall-på-windows-x64-den-24-december-2026"></a>

## Earlier result: one WebSocket version, 99773d97

**The server and the tests have used the same WebSocket version, 0.29.0, since 24 December 2026.**
[The change in #17](https://github.com/KarlssonChristoffer/styr-next/pull/17) is included in
[99773d97](https://github.com/KarlssonChristoffer/styr-next/tree/99773d9786193af589dcc66e908139d9b49f9ad9). Compared with 09c2ad22, the
number of Rust package versions needed only for tests fell from 8 to 5. Three disappeared from both the Windows tree and the lockfile:
`tokio-tungstenite` 0.27.0, `tungstenite` 0.27.0 and `utf-8` 0.7.6.

With [the same counting method](#how-to-check-the-numbers), the 203 ordinary package versions and the 90 added for building were unchanged
at 99773d97. Including tests, the total fell from 301 to **298**. The whole Cargo.lock went from 497 to 494 external entries. npm stayed at
71 package versions for Windows x64. The Rust figures in this section predate the `win32job` update above.

<a name="historisk-jämförelse-före-17"></a>

## Historical comparison before #17

This compares [old Styr · 40c2655c](https://github.com/KarlssonChristoffer/styr/tree/40c2655cfdcb3600820be0a0338dea62e7315362) with
[styr-next · 09c2ad22](https://github.com/KarlssonChristoffer/styr-next/tree/09c2ad22c706939c0001123ae805112ece4fd8e1) on Windows x64 with
MSVC. All counts in this section belong to those two commits. Old Styr did more. Part of the reduction comes from leaving those features out of
[the goals for new Styr](PROJECT.md).

<a name="hur-många-paket-behövde-vi-följa"></a>

### How many packages did we have to keep track of?

Direct packages are the ones the project chooses itself. Indirect packages come with them. The table counts each external name and version
once within its ecosystem. A version used by both the program and the tests is counted under the program.

| Rust, whole Windows workspace | Old, 40c2655c | New, 09c2ad22 |
|---|---:|---:|
| Direct ordinary dependencies | 36 | 15 |
| Indirect ordinary dependencies | 268 | 188 |
| **Ordinary, combined** | **304** | **203** |
| Added for building, including procedural macros | 91 | 90 |
| Added for tests and test programs | 1 | 8 |
| **Total on Windows** | **396** | **301** |
| Additional external entries in Cargo.lock | 213 | 196 |

The server alone went from 239 to 96 ordinary package versions (`hubd` and `styrd`). The shell had 141 in both cases (`hub-app` and `styr`).
With build tools, the corresponding counts were 285 → 114 and 233 → 233. The server and shell share packages. The counts describe the dependency
tree, not the number of installed programs, the code the linker keeps, file size or startup time.

| npm, Windows x64 according to the lockfile | Old, 40c2655c | New, 09c2ad22 |
|---|---:|---:|
| Direct under dependencies | 20 | 8 |
| Indirect under dependencies | 110 | 1 |
| Direct development tools | 9 | 8 |
| Indirect development dependencies | 66 | 54 |
| **Unique names and versions** | **205** | **71** |
| Extra install location for the same version | 1 | 1 |
| Locations for other platforms | 35 | 36 |
| **All locations in package-lock.json except the root** | **241** | **108** |

npm describes how the app is built. Svelte, for example, is declared as a development tool but used in the window. The only indirect entry
under dependencies in the new app is type definitions, `@types/trusted-types` through DOMPurify. The two locations for `magic-string` 1.5.3
count as one version. The old app had a similar duplicate of `obug` 3.0.0.

<a name="vad-försvann-och-vad-användes-fortfarande"></a>

### What disappeared and what was still used?

- **Server.** Talking directly to Claude Code replaces the need for agent-client-protocol. The old direct choices also included terminal handling,
  a keyring, spreadsheets, QR codes, system statistics and logging tools. The new server uses anyhow for errors, axum and tower-http for the API
  and access from the window, tokio and futures for asynchronous work, rusqlite with bundled SQLite for history, serde and serde_json for data,
  base64 for pictures, and uuid for identifiers and random values. Both v4 and v7 are used.
- **Shell.** Tauri, dialog and notifications are used in `shell/src/main.rs`. Both the shell and the server use serde_json. That is why eleven
  direct choices in the server and five in the shell make fifteen unique ones. tauri-build is the direct build dependency in both generations.
  Among other things, it registers allowed commands in `shell/build.rs`.
- **Windows.** win32job ties the child processes to the server's lifetime. Rust's check of the library alone flagged the package as unused.
  It is used in the executable, [`server/src/main.rs:36–44`](https://github.com/KarlssonChristoffer/styr-next/blob/09c2ad22c706939c0001123ae805112ece4fd8e1/server/src/main.rs#L36-L44).
  windows-sys is used for windows and links in `shell/src/main.rs`. Both are among the fifteen. Old Styr also had keyring as a direct
  dependency for Windows and libc as one for Linux with GNU. Do not manually delete the entries in Cargo.lock that are outside the Windows tree.
- **Window.** Seven extra fonts, two terminal packages, html-to-image, KaTeX and Mermaid are gone. Both Geist fonts are imported in
  `app/src/main.ts`. The Tauri API, dialog and notifications are used in `app/src/lib/native.ts`. In `app/src/lib/markdown.ts`, marked parses the
  text, DOMPurify sanitizes HTML and highlight.js colours code. Dropping the last one removes the colouring. Keep sanitizing the agent's content.
- **App build and tests.** Vite, Svelte, its Vite plugin and the Tauri CLI build the app. TypeScript, @tsconfig/svelte and svelte-check are used
  for type checking. Vitest runs the tests and also provides `vitest/config` to Vite. The old coverage tool @vitest/coverage-v8 is gone.
  The Windows variants of the Tauri CLI, Rolldown and Lightning CSS, and Vite's optional napi-windows-process-start-time, are among the new
  development entries.
- **Server tests.** reqwest is the HTTP client, tempfile isolates test data and tokio-tungstenite connects a test client. In old Styr, both
  reqwest and tokio-tungstenite were direct ordinary dependencies. That move is part of why the test column grew. The other five versions
  added in the new test tree are ipnet, try-lock, want, tungstenite 0.27 and utf-8.
- **Outside the package managers.** The Windows window needs WebView2. Claude Code does the actual work. Git and gh are used for project and PR
  information, OpenSSH for remote threads. Playwright is used separately in the browser test. They are not separate entries in the tables'
  totals of project packages.

<a name="historiska-rekommendationer-för-09c2ad22"></a>

## Historical recommendations for 09c2ad22

These describe the code at 09c2ad22. Counts and line numbers refer to that commit.

<a name="1-ta-bort-det-äldre-websocket-spåret-i-testerna-genomfört-i-17"></a>

### 1. Remove the older WebSocket branch from the tests (done in #17)

Axum already brings in tokio-tungstenite 0.29.0 with connection and handshake support. `server/Cargo.toml` selects 0.27 for the tests. In the
Windows tree, utf-8 0.7.6 comes only through tungstenite 0.27.0 and tokio-tungstenite 0.27.0. Keep the test's direct declaration but point it
to 0.29. This needs no change to the server's communication.

**Tried before the change.** I built `server/tests/threads.rs` with Cargo and then linked the same unchanged test source with rustc against each
version using `--extern tokio_tungstenite`. Both test programs listed 28 tests. A separate test with `tokio::io::duplex`, a WebSocket handshake and
text in both directions passed with both versions. No port was opened.

**Approve only when** a new locked build without 0.27 passes the whole thread suite with the fake agent on Windows, Linux and macOS, especially
reconnection and denied access. Check that the three old entries are gone and that the ordinary Windows tree is unchanged. The 28 tests were
built and listed here, not run.

<a name="2-minska-serverns-användning-av-futures"></a>

### 2. Reduce the server's use of futures (done)

See [the result](#current-totals-after-moving-futures-to-the-tests). The text below describes 09c2ad22.

The only direct use in the product code is the return type `BoxFuture` in
[`server/src/claude.rs:81`](https://github.com/KarlssonChristoffer/styr-next/blob/09c2ad22c706939c0001123ae805112ece4fd8e1/server/src/claude.rs#L81).
It can be expressed with the standard library's Pin, Box, Future and Send. If so, move futures to the test dependencies for StreamExt and SinkExt in
`server/tests/threads.rs`. At 09c2ad22, futures is the only route to futures-executor in the ordinary Windows tree. Axum still needs smaller
futures subpackages. This reduces the product's direct dependencies but may not shrink the lockfile.

**Approve only when** the ordinary server graph has neither futures nor futures-executor, the engine can still stream text and be stopped, and the
thread tests pass. The type change was not made in that review.

<a name="3-begränsa-funktioner-bara-där-det-ger-något"></a>

### 3. Limit features only where it helps

Tokio selects `full`. The server uses networking, processes, signals, time, synchronization, asynchronous reading and writing, macros and the
multithreaded runtime. I found no direct calls to Tokio's file system or standard streams. Try a narrower selection separately. Use
`cargo tree -e features -i tokio -p styrd` to check which features other packages enable anyway. Keep the change only if locked builds and all tests
work and the comparison shows a real gain. This review contains no measured speed gain.

<a name="så-kontrolleras-siffrorna"></a>

## How to check the numbers

Run from the root of each version. For old Styr, add `--exclude mock-agent` to the first two lines. That local test program belongs to
the third line. For direct packages, add `--depth 1` to the first line. For individual programs, replace `--workspace` with `-p styrd` or
the corresponding name.

```text
cargo tree --locked --target x86_64-pc-windows-msvc --workspace --prefix none -e normal,no-proc-macro
cargo tree --locked --target x86_64-pc-windows-msvc --workspace --prefix none -e normal,build
cargo tree --locked --target x86_64-pc-windows-msvc --workspace --prefix none -e normal,build,dev
```

Count unique pairs of the first two words on each package line after removing the workspace's own packages. The differences between the sets
give the packages added for building and testing. Compare the last set with the external entries in Cargo.lock. On a host other than Windows,
the build set lacks the three packages named in [the current totals](#current-totals-after-leaving-out-tauris-asset-compression).

For npm, read `packages` in `app/package-lock.json`, skip the root, select entries that allow win32 and x64 according to os and cpu, split by dev,
and count unique package names after the last node_modules/ together with their version. Compatible optional entries are included. This is an
inventory of the locked selection, not a measurement of installed size.

For the original comparison at 09c2ad22, the package check, the app's type check, 46 app tests, the app's production build, 16 Rust library tests,
two SSH tests with test data, the recovery test and Clippy passed on Windows. An optional performance test was turned off. No installation package
was built. Old Styr was only read for the comparison.
