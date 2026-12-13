# TypeScript SDK `launch()` on Windows

Status: branch notes for the change that makes `JcodeClient.launch()` work on
Windows. Delete or fold into `sdk/typescript/RELEASING.md` once it lands.

## The gap

`launch()` ran `jcode --no-update api-bridge --api-socket <path>` and waited for
`<path>` to exist as a file. Neither holds on Windows:

1. The `api-bridge` subcommand is compiled for Unix only (`src/cli/args.rs`,
   `Command::ApiBridge`, and the `jcode-harness-api-server` dependency in the
   root `Cargo.toml`). Released `jcode.exe` builds answer
   `unrecognized subcommand 'api-bridge'`.
2. Windows named pipes have no file, so the `fs.existsSync(socketPath)` wait
   never succeeds, even with a bridge running.
3. `close()` stops the daemon with `process.kill(-pid, ...)`. On Windows a
   negative pid throws and `process.kill(pid)` ends that one process, leaving
   its helpers behind.

Measured on Windows 11 with `jcode.exe` v1.7.0 and a v0.94.0 runtime: both
reject `api-bridge`. A `jcode-harness-api-bridge` built from the same source
connects to a `jcode serve` daemon on a named pipe, and the pinned SDK's
`connect()`, `ping`, `listSessions` and `createSession` all pass.

## What this change does (route A: the SDK starts the bridge itself)

This mirrors `crates/jcode-sdk/src/launch.rs` (`ensure_runtime` and
`shared_bridge_launch`, from d2be4dc6a), which already does this for Desktop.

- `release.yml` builds `jcode-harness-api-bridge` for Windows x86_64 and
  aarch64 beside `jcode.exe`, signs it with the same step, and attaches
  `jcode-harness-api-bridge-windows-<arch>.exe` and `.tar.gz` to the release.
- `scripts/prepare_sdk_runtime_packages.sh` puts it in the two win32 packages as
  `bin/jcode-harness-api-bridge.exe`, and stops if the archive is missing.
  `publish-typescript-sdk.yml` downloads the two new archives.
- `sdk/typescript/src/launch.ts`, where the CLI has no `api-bridge`
  (win32): fail with `bridge_not_found` before creating anything if the bridge
  exe is not next to the CLI; start `jcode --no-update serve`; wait until its
  pipe accepts; start the bridge with `[api, daemon]` socket arguments; wait
  until the API pipe accepts. Readiness dials `transportEndpoint()`; Unix keeps
  its file check.
- Stopping uses `taskkill /PID <pid> /T /F` on the daemon, then the bridge, both
  from `close()` and from the process "exit" handler. There is no graceful
  Windows signal for a console-less daemon, so the daemon gets no flush window.
- Tests: win32 plan tests run on every platform; a launch test with a package
  lacking the bridge exe runs on Windows; an end-to-end test (hello, session,
  close, no process left) runs on Windows when
  `JCODE_SDK_WINDOWS_RUNTIME_DIR` names a folder with both executables.

The three `launch.test.ts` tests that stand in for jcode with a `#!/bin/sh`
script (`swarmModel`, `wakeMode`, auto-update opt-out) stay skipped on Windows:
Windows cannot spawn a script as an executable. The win32 plan tests assert the
same environment and argv facts.

## The smaller alternative (route B: let `jcode api-bridge` compile on Windows)

Remove the Unix gate so the CLI serves the bridge there too. Then `launch()`
needs only the readiness (dial) and stop (`taskkill /T`) fixes, and no daemon or
second-executable handling.

Gates to lift: `src/cli/args.rs:693` (and the `--api-socket` alias note),
`src/cli/dispatch.rs` (lines 39, 49, 184, 253, 332, 396), `src/cli/proctitle.rs:17`,
and the `cfg(unix)` dependency block at `Cargo.toml:256-262` (the bridge crate
already builds on Windows; its only Unix-only dependency is `libc`).

Why this branch does not take it:

- It helps only runtimes built after it merges. Every released `jcode.exe` still
  lacks the subcommand, so an SDK pinned to an older runtime package, or a
  user-supplied `binary`, would still need route A. Route A works with any
  runtime that ships the bridge exe.
- It changes the main binary's CLI surface and startup paths, including the
  daemon auto-spawn inside the bridge (`spawn_server` on Windows has not been
  exercised for this), while route A changes release packaging and one SDK file.
- Route A matches what the Rust SDK and Desktop already ship, so the two SDKs
  keep one Windows story.

The two routes combine: with route A in place, a later route B change can make
`cliServesApiBridge()` return true on Windows and drop the second process.

## Not covered

- Linux and macOS launch tests were not run for this change (the work was done on
  Windows); the Unix code path is unchanged apart from sharing the new helper
  structure.
- Release-profile bridge builds and the signed-artifact steps in `release.yml`
  ran nowhere; only the YAML parses.
- Older releases have no bridge archive, so `publish-typescript-sdk.yml` fails
  for them. Re-publishing an old tag needs the bridge built and attached first.
