# LOKI Server

<img src="packaging/icon/loki.png" alt="The LOKI icon: the Algiz rune grown into a world tree, ringed by nine gold realms" width="128">

**Your services, held together.**

By [Aspenini](https://github.com/Aspenini) · [GitHub](https://github.com/LOKI-Server/LOKI) · [MIT license](LICENSE)

LOKI is a self-hosted Rust account server, application host, Caddy controller, and
read-only file-sharing portal. Each installation owns its accounts. Your apps
remain independent packages with their own repositories and data. Apps are
portable WASI components: LOKI supplies their HTTP server, identity, SQLite,
uploads, and file streaming. Native process packages are no longer supported as
of LOKI 0.3.

The SDK also provides app-scoped JSON values and generated files, stored under
`app-data/APP_ID/storage` in the configured LOKI data directory. These participate
in backups and app rollback. See the [storage API](crates/loki-sdk/README.md#persistent-app-storage)
and complete [Branch Notes example](examples/storage-notes/README.md).

## Start here

For the portable Windows bundle, extract the ZIP and run `loki-server.exe`.
Choose **Open LOKI** from its system tray icon to begin setup. Rust and the Visual
C++ runtime do not need to be installed. Keep the bundled `caddy.exe` next to LOKI.
Runtime bundles and the Windows installer include only LOKI, Caddy, and
license/source notices. Plugin development tools are distributed separately.

From source, install Rust and run:

```powershell
cargo run -p loki-server -- --no-tray
```

Open the local setup URL printed in the terminal. Its one-time token is also
stored in `setup-token.txt` inside LOKI's data directory. Create the owner and
choose your canonical public URL **before importing apps**. The setup token stops
working as soon as the owner exists. On Windows, **Open LOKI** in the tray includes
the setup token automatically before initialization.

For an isolated development installation:

```powershell
cargo run -p loki-server -- --data-dir ./dev-data --bind 127.0.0.1:7070 --no-tray
```

For public hosting, choose an HTTPS origin such as `https://loki.example.com`.
Use **Server settings** to configure Caddy, and give each app or forwarded service
its own hostname. DNS and router port forwarding belong to your network: point
the hostnames at your public address and forward TCP 80/443. Diagnostics reports
DNS and local listeners; it cannot prove reachability from another network.

Release bundles include Caddy next to LOKI. Source builds use `caddy` from PATH
unless you select another executable in settings. You can run locally without
Caddy using loopback HTTP URLs.

## What you can manage

- **Overview:** apps and connected services come first, as tiles anyone can pin and
  reorder for themselves. LOKI asks every enabled service whether it answers,
  about every 30 seconds, and shows which are down. Open pages follow changes by
  themselves. **Ctrl+K** finds any app, share, repository, person or setting.
- **Accounts:** open, approval-required, or owner-created registration; profile,
  avatar, optional unverified email, password, TOTP, recovery codes, and revocable
  browser sessions. Approval-required is the default.
- **People and groups:** grant individual or group access to apps, file shares,
  and gated routes. Members join the default Members group when approved. New
  resources are restricted to the owner. App administrator access is separate
  from LOKI ownership.
- **Applications:** import a local `.loki-app`, configure it, enable/disable,
  restart, inspect logs, update, roll back, or uninstall while retaining data.
  One instance per app is supported. Apps have restricted host APIs and bounded
  guest memory, CPU fuel, and request time.
- **Routes and services:** manage Caddy hostnames/upstreams and control existing
  Windows services, systemd units, or Homebrew services with the permissions of
  the user running LOKI. Jellyfin keeps its own authentication. The optional LOKI
  browser gate is intended for browser services, not native media clients.
- **File shares:** choose server folders remotely, browse and sort listings,
  preview safe formats, and download files. Files stay in place; browser uploads,
  edits, and guest bearer links are not part of this release. Each share can
  ignore extensions such as `.tmp, .bak, .psd, .tar.gz`. Matching ignores case
  across all subfolders; excluded files cannot be listed, previewed, or downloaded
  through that share. Folders remain browsable and files on disk are untouched.
  Native download clients can use the separate read-only [Files API](docs/files-api.md)
  under `/files/v1`, with shared account device tokens, file metadata, optional SHA-256
  checksums, and resumable downloads. Download access follows share permissions
  independently of Save sync.
- **Storage:** create/download backups; move data or restore a local backup into
  an empty directory and restart from the web UI. The original installation is
  retained. External shared folders keep their original absolute paths.

The green dashboard is served entirely by LOKI. It uses embedded Askama HTML,
CSS, and framework-free JavaScript, with no CDN or Node.js runtime dependency.

## Save sync

LOKI can keep per-user folders in sync between devices, such as emulator saves
on an Android handheld and a desktop. The server is authoritative and keeps
version history, so a conflict or a bad sync never loses a save: restore one
file, show deleted files, roll a whole folder back to an earlier time, or
download a folder (now or as it was) as a ZIP. Grant the
**Save sync** resource to the people who should use it, then pair each device
from **Account → Devices** in the dashboard. The same device login also opens
file shares in the clients, with no second sign-in. Quotas are per user.

Clients use a versioned HTTP/JSON API under `/sync/v1` and can be written in any
language. See the [client guide](docs/sync-api.md), its [OpenAPI description](docs/sync-api.yaml)
for generating Kotlin, C#, or TypeScript bindings, and the standard-library
[Python reference client](examples/sync-reference-client/README.md).

## File-server downloads

Use **File shares → Share a folder** to share a folder on the server. People
with access can download individual files or entire subfolders. The web browser
downloads folders as ZIP archives. LOKI Client on desktop and Android saves them
as folders, checking every file against its SHA-256.

## Key vault

**Key vault** in the dashboard and in LOKI Client for desktop keeps your
passwords, access tokens and key files. An entry is a name and a value, with a
**Copy** button, and can carry files up to 5 MB each, such as a keystore next to
its password. Every account has its own vault, and the dashboard shows nobody
another person's.

A paired device asks for your LOKI password once before it opens the vault.
**Lock**, signing the device out, or changing your password closes it again.

Values and files are encrypted in the database with the server's `vault.key`.
Names, file names, sizes and dates are not. This is not end-to-end encryption:
whoever controls the server's data folder or a full backup has both the database
and the key, so protect them accordingly. **Export my data** leaves the vault
out. See the [key vault API](docs/vault-api.md) to write a client.

## Repositories and personal storage

Open **Repositories** to create and browse private Skald repositories, grant
access to LOKI users and groups, and manage issues and pull requests. Install
the [Skald client](https://github.com/LOKI-Server/skald-vcs), then use the repository's remote URL
and a token from **My account → Skald credentials**. A complete clone works
offline, including history and binary assets. Paired desktop tools can use the
[management API](docs/management-api.md) to exchange device access for a
repository-scoped token.

A repository can hold protected files that stay out of its history, such as
credentials and signing keys. A `.skaldsecrets` file names them, their contents
are stored sealed, and only accounts with Secret Access receive them. The
repository's owner grants and revokes it from **Settings → Secrets**.

Before upgrading a server that hosted Git repositories, follow the
[legacy backup and snapshot import guide](docs/private-services.md#preserve-existing-git-hosted-data).

Approved apps can save files in private folders for signed-in users.
**Account → Export my data** lets users choose their app folders, current Save
Sync files, and profile. Installation backups include these app files.

## Install Bigshot Voter

In **Applications**, choose **Browse apps** and install Bigshot Voter from the
[LOKI app registry](https://loki-server.github.io/apps/). Or download its package from the
[Bigshot Voter releases](https://github.com/LOKI-Server/bigshot-voter/releases), or build
it from that repository:

```powershell
cargo install cargo-loki --locked
rustup target add wasm32-wasip2
cargo loki package
```

Import the resulting `.loki-app` in **Applications**. Then grant access to Members or
selected people, and enable it. The same package works on all supported LOKI
hosts. The owner automatically receives app administrator access. Without a
public hostname, Bigshot uses `http://bigshot-voter.localhost:7070` (with your
actual LOKI port), sharing LOKI's listener while retaining a separate browser
origin. For public hosting, set a hostname and enable Caddy.

Bigshot uses LOKI exclusively. Accounts, panels, and files from its older
standalone installations are not imported.

## Build a plugin

The workspace contains four crates:

- [loki-server](crates/loki-server): the server and embedded dashboard.
- [loki-sdk](crates/loki-sdk): typed HTTP handlers, identity, configuration, SQLite, forms, uploads, streaming, and optional Askama support. The SDK owns the WIT bindings.
- [cargo-loki](crates/cargo-loki): scaffolding, builds, checksummed packages, and a local development loop.
- [xtask](crates/xtask): local `cargo xtask` commands for portable bundles, idle benchmarks, and smoke checks. It is not included in release builds.

```powershell
cargo install cargo-loki --locked
rustup target add wasm32-wasip2
cargo loki new my-app
cd my-app
cargo loki build
cargo loki package
cargo loki dev --server PATH_TO_LOKI_SERVER
```

`loki-sdk` and `cargo-loki` come from crates.io. To build an app against this
checkout's SDK instead, pass `--sdk-path crates/loki-sdk` to `cargo loki new` (or
set `LOKI_SDK_PATH`). Plugin metadata lives in `Cargo.toml`; no app-specific
packaging script or handwritten bindings are needed.

`cargo loki dev` runs a separate loopback-only installation in the plugin's
`target/loki/dev/APP_ID` directory, creates development credentials, installs the
app, and watches source/templates/assets for changes. It prints the sign-in and
URLs. Ctrl+C stops its server. It requires a built LOKI server; it can find one
next to `cargo-loki` or on PATH. Caddy and sign-in startup remain disabled in this
profile. `--port 0` chooses an available port; `--no-watch` skips rebuilding.

See the [app guide](docs/apps.md) for packages, identity, the host API and
limits, the [SDK guide](crates/loki-sdk/README.md), and the
[tool commands](crates/cargo-loki/README.md).

## Data and recovery

Defaults use the platform's per-user local application data directory:
`%LOCALAPPDATA%/LOKI/LOKI/data` on Windows, the equivalent Application Support directory
on macOS, and the XDG data directory on Linux. The dashboard displays the actual
resolved path. `--data-dir` or `LOKI_HOME` overrides it. A UI relocation also saves
a default-location pointer in the user's configuration directory and updates
sign-in startup when enabled.

SQLite uses WAL and a small connection pool. Identity signing keys, account
credentials, app credentials, packages, avatars, Caddy state, and app data stay
under this directory. Backups contain private credentials: keep copies private.

Stop the server before owner recovery:

```powershell
loki-server --data-dir PATH recover-owner
```

This revokes the owner's sessions and TOTP and prints a one-time recovery link.
Ordinary member resets are issued from **People & groups**, expire after 24 hours,
and keep the member's TOTP enabled. Reset links store the token in the URL fragment
so it does not appear in HTTP request logs or referrers.

Offline restore preserves the current installation by requiring an empty target:

```powershell
loki-server --data-dir NEW_EMPTY_DIRECTORY restore BACKUP.zip
loki-server --data-dir NEW_EMPTY_DIRECTORY
```

Automatic startup is per-user sign-in, not a privileged system service. Windows
uses the current user's Run key, Linux an XDG autostart entry, and macOS a
LaunchAgent. Existing OS services may require independently configured access.

On Windows, switching from a portable copy to an installed copy preserves your
accounts/apps when both use the same data directory. Quit the portable server,
start the installed one, and enable startup in Server settings. If LOKI's
existing startup entry points at a different executable, a prompt shows both
paths and the data folder this copy will use. Confirm to replace the entry, or
cancel to leave it and your settings unchanged. A restored enabled setting is
also checked when saving. Disabling startup from another copy does not remove
the registered copy's entry. This changes startup only; keep your data directory
when deleting the old executable or portable folder.

When adopting an existing Caddy, preview and back up its live configuration,
then stop Patty or any other configuration writer. LOKI preserves that base and
adds its own routes. Never expose Caddy's management endpoint publicly.

To replace an existing instance's site configuration, select Existing Caddy
instance and leave Caddy base JSON blank. Preview and save to apply only LOKI's
routes. Existing mode preserves the running instance's administration settings,
including its default listener, so a reload does not rebind its management port.

Existing mode requires Caddy to be started separately. To have LOKI start its
bundled Caddy, disable Caddy management and save, then select LOKI-managed Caddy
process and enable management again. You can disable management even if the
existing instance is offline. When moving from a portable copy to an installed
copy, saved settings retain the previous mode and executable path; select the
installed `caddy.exe` if the old executable is no longer available.

## Development and verification

Loki builds against the published Skald crates from crates.io.

Repository automation is written in Rust. Run `cargo xtask --help` for bundling,
benchmarks, and the setup, SDK, storage, and Bigshot smoke workflows. See the
[task guide](crates/xtask/README.md) for prerequisites and installer commands.

```powershell
cargo fmt --all --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
Get-ChildItem crates/loki-server/static -Recurse -Filter *.js | ForEach-Object { node --check $_.FullName }
node --test crates/loki-server/tests/*.cjs
node --test crates/loki-server/tests/browser/dashboard.test.mjs
cargo xtask sdk-smoke --tool target/debug/cargo-loki.exe --server target/debug/loki-server.exe
```

The browser tests need Node 22, a built `loki-server` and Chrome or Edge, and are
skipped when one is missing. They use a throwaway installation on a free port. Set
`CHROME` or `LOKI_SERVER` to use other executables.

The Caddy integration test uses the local Caddy CLI, or `CADDY` if set. Tests that
use mock identity/Caddy APIs need loopback networking. Run verification commands
locally; this repository has no CI workflows.

Run the real WASI workflow after building LOKI and packaging Bigshot:

```powershell
cargo xtask wasi-smoke --loki target/debug/loki-server.exe --package ../bigshot-voter/target/loki/bigshot-voter-0.6.0.loki-app
```

This uses disposable data under `target/wasi-smoke-*`, not installed services or real
accounts. It exercises component readiness, host-managed sign-in, voting,
permission revocation, failed-update rollback, and backup/resume.

Two test components exercise the sandbox and realtime apps. `cargo test` runs
the builds [frozen](crates/loki-server/tests/fixtures/frozen/README.md) at each
supported SDK, which are never rebuilt, so a change that would break existing
apps fails. To test a fresh build instead:

```powershell
cargo build --release --target wasm32-wasip2 --manifest-path crates/loki-server/tests/fixtures/wasi-probe/Cargo.toml --target-dir target/wasi-probe
cargo build --release --target wasm32-wasip2 --manifest-path crates/loki-server/tests/fixtures/realtime-echo/Cargo.toml --target-dir target/realtime-echo
$env:LOKI_COMPONENT_FIXTURE="$PWD/target/wasi-probe/wasm32-wasip2/release/wasi_probe.wasm"
$env:LOKI_REALTIME_FIXTURE="$PWD/target/realtime-echo/wasm32-wasip2/release/realtime_echo.wasm"
cargo test -p loki-server --test components --test realtime
```

The probe checks denied filesystem, network and SQL access, withheld credentials,
missing capabilities, traps and resource limits. The echo app checks long-lived
state, ticks, file streaming, failure recovery, the LAN address and shutdown.

For the first-run setup and data-relocation regression check:

```powershell
cargo xtask setup-smoke target/release/loki-server.exe
```

If a setup submission was interrupted after the owner was saved, open `/login`
and use the credentials you chose. Setup links stop working once an owner exists.

Measure the core separately from apps and Caddy:

```powershell
cargo build --release
cargo xtask benchmark target/release/loki-server.exe
```

The engineering target is less than 75 MiB idle resident memory and less than
1% of one CPU core.
