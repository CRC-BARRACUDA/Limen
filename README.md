# Limen

*English · [Українська](README.ua.md)*

**A modular tool for security, analysis and audit.**

Limen is a modular security, analysis &amp; audit toolkit — a portable core that
turns small, single-purpose modules into a unified console. Instead of one
monolithic tool, you compose *capabilities* (endpoint queries, system
operations, …), each shipped as an independent module in whatever language fits.
Limen discovers them, brokers calls between them over one contract, manages their
install and trust from the Limen website, and renders the UI each module draws for itself.

Put very simply: Limen is an engine that brings modules together in one place and
lets them interact with one another.

> [!WARNING]
> **Limen 0.33.1 and older do not check signatures.**
> Those versions install updates and modules without verifying who made them.
> Starting with 0.34.0, Limen checks every update and module against the
> CRC-BARRACUDA team key before installing it.
>
> We recommend updating to 0.34.0 or newer, or installing it fresh.
> The update from 0.33.1 or older to 0.34.0 is itself not verified by Limen,
> because the old version cannot check it. To be sure of what you install,
> download the release by hand and verify it with GnuPG:
>
>     gpg --verify Limen-0.34.0-linux-x86_64.tar.gz.sig Limen-0.34.0-linux-x86_64.tar.gz
>
> Team key: `CRC-BARRACUDA <security@barracuda-team.tech>`
> Fingerprint: `8D15 1FD2 3190 7502 BBFA 528E 140A BA21 2445 18B8`

---

## What it is

- **Portable / USB-first.** The app's base directory is the executable's own
  folder (override with `$LIMEN_HOME`). Modules, SDKs, settings, trust store, and
  bundled interpreters all live next to the binary — nothing touches `~`.
- **Module system, two transports, one contract.** Every module speaks the same
  JSON-RPC contract over one of:
  1. **stdio subprocess** (default) — any language (Python / JS / Lua / Go …)
     "just runs";
  2. **native C-ABI** (`libloading`, opt-in, trusted) — compiled `.so` / `.dll`
     / `.dylib` for Rust / C / Go.
- **Capability broker.** Modules declare the capabilities they *provide* and
  *require* in a `limen.toml` manifest. A module calls
  `host.call(capability, method, params)` and the core routes it to whichever
  module provides that capability. The core builds a semver dependency DAG,
  topo-sorts it, and rejects cycles.
- **Package manager.** `limen-cli add sysinfo` takes a module from the Limen
  website by its name, with the modules it depends on — each at a version
  its requirement allows — checks the team's signature and the sha256 digest,
  records it in a lockfile, and installs. Native modules get a prebuilt
  library for the platform from the same place.
- **Permissions & consent.** Manifests declare sensitive permissions (admin,
  network, subprocess, filesystem, elevated methods). Elevated methods prompt
  for consent at invocation time; granted trust is digest-pinned in `trust.json`.
- **Self-update.** On launch the app asks the Limen website in the background and
  offers an in-app update if a newer version is published. An update is installed
  only when the team's signature on it holds.
- **Multi-language UI.** The app ships in English and Ukrainian — taken from the
  OS locale on first run, switchable in Settings. Modules translate their own
  views through the SDK, so their text follows the same setting.

## Layout

```
src/
  limen-proto      the JSON-RPC contract + manifest types
  limen-host       runtime, module loader, capability broker, services for modules
  limen-core       the engine + on-disk conventions (paths, config, setup, update)
  limen-registry   package manager for the Limen website (install / lock / trust / verify)
  limen-cli        command-line frontend   (binary: limen-cli)
  limen-gui        egui/eframe desktop app  (binary: Limen)
  limen-sdk-rust   Rust module SDK (incl. a UI builder)
sdk/               injected module SDKs for Python / JS / Lua
modules/           first-party / demo modules (each is its own git repo)
scripts/           packaging
```

Core crates keep their `.rs` files directly under `src/<crate>/` (each `Cargo.toml`
sets explicit `[lib]`/`[[bin]]` paths).

## Building & running

Rust stable toolchain required. Development happens on **debug** builds:

```bash
# GUI
cargo run -p limen-gui

# CLI
cargo run -p limen-cli -- <command>
```

### Running without a 3D accelerator

The GUI draws its window with OpenGL and needs **version 2.0 or newer**. On a virtual machine,
a remote session, or a PC with no 3D driver, Windows only offers a software OpenGL 1.1 — so
`Limen` reports that it cannot start and exits.

To render in software instead, download `mesa3d-<version>-release-msvc.7z` from
[pal1000/mesa-dist-win](https://github.com/pal1000/mesa-dist-win/releases) and copy these three
files out of its `x64/` folder into the same folder as `Limen.exe`:

| File | Why |
|---|---|
| `opengl32.dll` | the driver entry point Windows looks up |
| `libgallium_wgl.dll` | the renderer itself (this one is ~59 MB) |
| `dxil.dll` | shader compilation for Mesa's default Windows driver |

Limen then starts normally and everything works — rendering just runs on the CPU, so it is
slower than a real GPU. All three files are needed; with `dxil.dll` missing the app fails
silently.

> ⚠️ **Only do this on a machine that has no 3D acceleration.** These files *replace* the system
> OpenGL driver for whatever sits next to them, so putting them beside `Limen.exe` on a PC with a
> working GPU will **disable** hardware acceleration and make it slower.

`limen-cli` does all the same work with no GPU at all, and is unaffected.

### Release + packaging

Both scripts read the version from `[workspace.package]` in `Cargo.toml`, build
`Limen` + `limen-cli` in release, and write to `dist/` for the build machine's
architecture.

**Linux**

```bash
./scripts/package-linux.sh
```

| Artifact | What |
|---|---|
| `Limen-<ver>-linux-<arch>.tar.gz` | Distribution tarball — `Limen`, `limen-cli`, `LICENSE`, `JetBrainsMono-OFL.txt` (stripped) |
| `Limen-<ver>-linux-<arch>.tar.gz.sha256` | Checksum |

**Windows**

```powershell
.\scripts\package-windows.ps1
```

Needs 7-Zip (`winget install 7zip.7zip`) — on `PATH`, in a usual install
location, or registered in `HKLM\SOFTWARE\7-Zip`. There is no strip step:
Windows keeps debug info in a separate `.pdb`, so the release `.exe` is already
lean.

| Artifact | What |
|---|---|
| `Limen-<ver>-windows-<arch>.7z` | Distribution archive — `Limen.exe`, `limen-cli.exe`, `LICENSE`, `JetBrainsMono-OFL.txt` |
| `Limen-<ver>-windows-<arch>.7z.sha256` | Checksum |
| `Limen-<ver>-windows-<arch>.exe` | Raw GUI binary, for the in-app self-update |

> **Naming release assets matters.** The self-updater picks the first asset whose
> filename contains **both** the OS and arch tokens (`linux`/`windows`,
> `x86_64`/`aarch64`). It prefers a raw binary — renamed straight over the
> running executable — and otherwise falls back to an archive it extracts the
> executable from (`.tar.gz` / `.tgz` / `.tar` / `.zip` / `.7z`). Keep the
> `<ver>-<os>-<arch>` stem: a bare `Limen.exe` carries no tokens and is
> invisible to the updater.

## CLI

```
limen-cli modules              list installed modules and their capabilities
limen-cli describe <cap>       show a capability provider's self-description
limen-cli run <cap> <method>   invoke a capability method (--params JSON, --target ID)
limen-cli add <ref>            install a module + deps (its name[@ver], or a local path)
limen-cli list                 list installed modules from the lockfile
limen-cli source               show where modules come from: the Limen website, and whether it answers
limen-cli workspace            list the workspaces you belong to, with the sign-in made in the window
                               (limen-cli has none of its own; it reads the system keychain)
limen-cli update [name]        bring modules to their newest release (all, or one by name);
                               what is not newer, and your own copies, stay as they are
limen-cli remove <name>        uninstall a module (sysinfo is the team's; org1/sysinfo an organization's)
limen-cli prefer [name]        when two modules provide one capability: show which runs, or choose it
limen-cli permissions          show every module's declared permissions and trust status
limen-cli trust <name>         approve a module (pins its current content digest)
limen-cli untrust <name>       revoke approval
limen-cli verify               sha256 tamper-check installed modules vs the lockfile;
                               fails when one is changed or missing
limen-cli demo                 run the cross-language, cross-transport demo (needs the demo modules,
                               which are in the source tree, not in an installed Limen)
```

On a machine with no window and no keychain — a server, a CI job — give
`limen-cli` a personal API key of the platform in `LIMEN_TOKEN`:

```
LIMEN_TOKEN=apt_... limen-cli --workspace dev update
```

When it is set, `limen-cli` asks the website with it instead of the sign-in in
the keychain, and does not open the keychain; `limen-cli workspace` says which
of the two is used. The key is sent only to the website's `/api/v1/workspaces…`,
never along a redirect. It is never written to disk, printed or put on a
command line, and it is removed from the environment of every module and
program Limen starts. It is not renewed: when the website refuses it, replace
it. An empty or malformed key is an error; Limen does not fall back to the
keychain. The window does not use it.

## Writing a module

A module is a directory with a `limen.toml` manifest plus an entry point. Minimal
manifest:

```toml
[module]
name = "local-devices"                # the identifier other modules resolve
display_name = "Local Devices"        # pretty name on the card (falls back to name)
description = "Enumerates locally attached devices."
tags = ["hardware", "inventory"]       # grouping/filtering in the module manager
version = "0.1.0"
language = "native"          # or "python" | "js" | "lua"
entry = "local_devices"      # binary/script/lib entry
abi = "rpc"                  # rpc (default, over stdio) | native (in-process C-ABI)
repo = "CRC-BARRACUDA/limen-local-devices"

[provides]
capabilities = ["devices.local"]

[permissions]
subprocess = true
```

`display_name` and `description` are what the module card shows, in the installed
list and in the available-modules list alike. `tags` renders as clickable `#chips`
on the card — clicking one filters the list by it, and tags are matched by the
search box too. Both are the **English defaults** —
add a `locales/<lang>.toml` next to the manifest with `[module] title` /
`description` to override them per language:

```toml
# locales/uk.toml
[module]
title = "Локальні пристрої"
description = "Перелічує локально під'єднані пристрої."
```

### Dependencies

A module that cannot work without another names it in `[dependencies]`: the
module's **name** and the **versions** of it that will do, written as a
[semver requirement](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html).
Installing the module installs those too; one that is installed already at a
version that will do is left as it is.

```toml
[dependencies]
crowdstrike = ">=0.2"               # a module of the team's, by its name
"org1/scan" = "^1"                  # another publisher's, with its owner
helper = { path = "../helper" }     # a directory on this machine, while you write it

# Not installed with the module: offered when the user presses a button that
# needs the capability, and installed if they say yes.
[optional.capabilities]
"report.build" = ">=0.1"

[optional.dependencies]
report = ">=0.1"
virustotal = { version = ">=1.0", provides = ["vt.lookup"] }
```

- A name alone is a module of the team's; `"owner/name"` is that publisher's.
  This version of Limen installs the team's only. `limen`, `local` and
  `github` are nobody's, and a module is named once in a table.
- **A repository is not a dependency.** `crowdstrike = "CRC-BARRACUDA/limen-crowdstrike"`
  and `{ repo = "…" }` are what manifests had before modules came from the
  website: a module with such a line is not installed, and the error gives
  the line to write instead. The website refuses it at upload as well, and
  `path` with it.
- When two modules need versions of a third that no one version is, nothing
  is installed and the error names both.
- `[requires.capabilities]` is a different thing: what the module calls at
  run time, whoever provides it. `[dependencies]` is what to install so that
  somebody does.

A module that needs a newer Limen says so in `[module]`:

```toml
[module]
limen = ">=1.0.0"
```

A Limen that is older does not install it, does not offer it as an update and
does not load it, and says which Limen it needs.

Modules get an SDK injected at spawn time (Python / JS / Lua) or link the Rust
SDK. All expose the same surface — `host.call` / `emit` / `subscribe` / `about`
/ `log` — plus a UI builder (`Window` / `Label` / `Text` / `Select` / `Button`
/ `Row` / `Separator` / `Table`) whose returned view spec the GUI renders. A
module drawing its own UI returns that spec from a `ui` method; actions that
return a new view spec re-render in place.

Modules are developed in their own repositories (`CRC-BARRACUDA/limen-<name>`),
are **not** part of this workspace, and are installed from the Limen website.

## License

Limen is free software: you may redistribute it and/or modify it under the terms
of the **GNU General Public License, version 3 or later**. See [LICENSE](LICENSE).

---

<p align="center"><sub>Powered by <b>CRC BARRACUDA</b></sub></p>
