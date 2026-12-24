This is the Windows x64 fork of [RBU by 5wi5wi][upstream].
The fork has its own installer and update channel. Both builds share
settings and history, so removing saved data affects both.

[upstream]: https://github.com/5wi5wi/RBU-Rust-Bulk-Uninstaller

<div align="center">
  <img src="assets/rbu-icon.svg" alt="RBU icon" width="112">
  <h1>RBU — Rust Bulk Uninstaller</h1>
  <p><strong>Bulk-uninstall Windows software, clean up leftovers, and keep your PC clean.</strong></p>
  <p>
    <a href="https://github.com/winters27/RBU-Rust-Bulk-Uninstaller/releases/latest"><img src="https://img.shields.io/badge/Download-Latest_Release-2ea44f?style=for-the-badge&amp;logo=github&amp;logoColor=white" alt="Download latest release"></a>
    <a href="https://github.com/5wi5wi/RBU-Rust-Bulk-Uninstaller/blob/main/CHANGELOG.md"><img src="https://img.shields.io/badge/Docs-Changelog-0969da?style=for-the-badge&amp;logo=gitbook&amp;logoColor=white" alt="Changelog"></a>
    <a href="https://github.com/5wi5wi/RBU-Rust-Bulk-Uninstaller/issues/new?template=bug_report.yml"><img src="https://img.shields.io/badge/Report-a_Bug-d73a4a?style=for-the-badge&amp;logo=github&amp;logoColor=white" alt="Report a bug"></a>
    <a href="https://github.com/5wi5wi/RBU-Rust-Bulk-Uninstaller/issues/new?template=feature_request.yml"><img src="https://img.shields.io/badge/Request-a_Feature-a371f7?style=for-the-badge&amp;logo=github&amp;logoColor=white" alt="Request a feature"></a>
  </p>
  <p>A fast, native Rust rewrite of Bulk Crap Uninstaller for Windows 10 and 11 (x64 &amp; Arm64).</p>
  <p>
    <a href="https://github.com/winters27/RBU-Rust-Bulk-Uninstaller/releases/latest"><img src="https://img.shields.io/github/v/release/winters27/RBU-Rust-Bulk-Uninstaller?style=for-the-badge&amp;logo=github&amp;logoColor=white&amp;label=Latest%20Release" alt="Latest release"></a>
    <a href="https://github.com/winters27/RBU-Rust-Bulk-Uninstaller/releases"><img src="https://img.shields.io/github/downloads/winters27/RBU-Rust-Bulk-Uninstaller/total?style=for-the-badge&amp;logo=github&amp;logoColor=white&amp;label=Downloads" alt="Total downloads"></a>
    <a href="https://github.com/5wi5wi/RBU-Rust-Bulk-Uninstaller/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/5wi5wi/RBU-Rust-Bulk-Uninstaller/ci.yml?branch=main&amp;style=for-the-badge&amp;logo=githubactions&amp;logoColor=white&amp;label=CI" alt="CI build status"></a>
    <a href="#installation"><img src="https://img.shields.io/badge/Platform-Windows%20x64%20%7C%20ARM64-0078D4?style=for-the-badge&amp;logo=windows11&amp;logoColor=white" alt="Platform: Windows x64 and ARM64"></a>
    <a href="#license"><img src="https://img.shields.io/badge/License-MIT%20%2F%20Apache--2.0-3da639?style=for-the-badge&amp;logo=opensourceinitiative&amp;logoColor=white" alt="License: MIT or Apache-2.0"></a>
    <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Built_with-Rust-000000?style=for-the-badge&amp;logo=rust&amp;logoColor=white" alt="Built with Rust"></a>
    <a href="https://rustyard.store/apps/rbu/"><img src="https://rustyard.store/badge.svg" alt="Listed on Rustyard" height="28"></a>
  </p>
  <!-- Pending listings: uncomment each line once the package is live.
    <img src="https://img.shields.io/badge/Scoop-RBU-2f81f7?style=for-the-badge" alt="Scoop">
    <img src="https://img.shields.io/badge/WinGet-RBU-0078D4?style=for-the-badge" alt="WinGet">
  -->
</div>

---

RBU is an independent, clean-room Rust rewrite of [Bulk Crap Uninstaller (BCU)](https://github.com/Klocman/Bulk-Crap-Uninstaller). It ships as self-contained native binaries (no .NET runtime, no WebView2, no background service, no telemetry) with both a Fluent-styled `egui` desktop app and a scriptable CLI sharing one engine.

> [!NOTE]
> RBU is inspired by BCU but is not affiliated with or endorsed by Klocman or the BCU project.

## Screenshots

| Dark | Light |
| --- | --- |
| ![RBU v0.7.0 Dark Theme](assets/screenshot-dark.png) | ![RBU v0.7.0 Light Theme](assets/screenshot-light.png) |

### RBU vs BCU comparison

https://github.com/user-attachments/assets/6d4133b4-62cc-4216-a092-bf14dd74c99d

## Highlights

- **14-Source Parallel Discovery:** Scans Registry (HKLM/HKCU 32- and 64-bit), MSI, Microsoft Store/MSIX, Winget, Scoop, Chocolatey, Steam, Epic, GOG, EA App, Ubisoft Connect, orphaned/portable app folders, plus opt-in Windows Optional Features and removable Windows Updates.
- **Modern 4-Zone Fluent UI:** Redesigned Startup Manager with a 2-column collapsible sidebar, status rails, synced source/scope pills, warning banner, and bidirectional **Boot** ↔ Startup Manager jumps. Applications adds `DRIVES` filtering, shared resizable table columns, pinned active-filter chips, grouped virtualized table (`New programs` by default, `Source`, `Publisher`, `Certificate`, `Install date`, `Size`), resizable **Disk Footprint** treemap with app icons and hover sync, slide-over **Inspector**, Dark/Light/System themes, and configurable Classic BCU row tinting.
- **Smart Bulk & Force Uninstall:** Runs interactive installers before quiet ones, supports opt-in parallel non-MSI execution (with serialized MSI), Chromium-aware exit verification, manual **Retry** / **Terminate Hung**, pre/post hooks, and **Force Uninstall** for broken uninstallers. Consistent **Abort** / **Terminate Hung** cancellation reaches Force hooks, removal stages, and AppX removal; Installer Quirks surface in CLI `--dry-run` and the Inspector.
- **Safe Leftover & Registry Cleanup:** Confidence-scored cleanup (`VeryGood` to `Bad`) for leftover folders, AppData/ProgramData, shortcuts, registry keys, scheduled tasks, dead uninstall entries, and unclaimed Program Files folders, with dedicated `WindowsComponent` guards and an opt-in elevated delete-on-reboot fallback for locked leftovers.
- **Fast Triage & Power Tools:** Background signature verification and folder sizing, persistent cross-search selection + **Selected Apps** popover, field/regex search, local tags (`Safe`, `Bloatware`, `Caution`), **Target Window** crosshair + `.lnk`/folder drag-and-drop matching, reusable `.rbul` presets and read-only `.bcul` list import (GUI & CLI), Startup Manager with inline toggles, default-browser web search, uninstall history, and SHA-256 verified in-app updates.

## Safety First

- **Starts unelevated** by design—elevate only when removing all-users apps, HKLM keys, or creating restore points.
- **Backups & Recycle Bin:** Registry keys are always exported to `.reg` backups before deletion, and files go to the Recycle Bin by default.
- **Hard guardrails:** System-path denylist, shared-leftover protection, generic-name guards, and strict Force Uninstall blocks for Protected, system, Store/AppX, game-launcher, MSI, and system-root entries.
- **Memory safety:** `rbu-core`, `rbu-cli`, and `rbu-gui` enforce `#![forbid(unsafe_code)]`; all Win32/WinRT FFI is isolated in `rbu-win32`.

## Installation

Download the latest release from [GitHub Releases](https://github.com/winters27/RBU-Rust-Bulk-Uninstaller/releases/latest):

| Platform | Installer | Portable ZIP |
| --- | --- | --- |
| Windows x64 | `rbu-<version>-x86_64-setup.exe` | `rbu-<version>-x86_64-pc-windows-msvc.zip` |

- **Installer:** Supports per-user (no admin) or all-users installs, optional shortcuts, and adding `rbu` to `PATH`.
- **Portable:** Extract and run `rbu-gui.exe` or `rbu.exe`.
- **Updates:** Built-in updater verifies every download against `SHA256SUMS.txt` over HTTPS.

> [!WARNING]
> Release binaries are not code-signed yet, so Windows SmartScreen may warn on first run. Verify the download hash against `SHA256SUMS.txt` before proceeding.

### Verify your download

Compare the SHA-256 value for the downloaded file with the matching
line in the same release's `SHA256SUMS.txt`. These fork builds are
unsigned and do not carry GitHub attestations.

```powershell
Get-FileHash -Algorithm SHA256 .\rbu-0.7.0-x86_64-setup.exe
```

### Uninstall & cleanup

- **Inno Setup install:** Uninstall RBU from Windows Settings, or run the uninstaller with `/VERYSILENT /PURGEDATA` for a silent uninstall that also removes saved settings, history, logs, and `.reg` backups.
- **Portable / Scoop:** `rbu self-clean --dry-run` previews removals. Run `rbu self-clean` to clear RBU caches and temp files, or `rbu self-clean --all --yes` to remove all saved RBU user data too.

## Quick Start

### GUI

Run `rbu-gui.exe`. Use the sidebar to search, filter, group, or tag apps, select everything you want to remove across searches, and click **Uninstall** (or **Uninstall Quietly** / **Force Uninstall**).

| Shortcut | Action |
| --- | --- |
| `Ctrl+F` | Focus search |
| `F5` | Rescan apps |
| `Ctrl+A` | Select all visible apps |
| `Up` / `Down` / `Space` | Navigate rows / toggle checkbox (or capture armed **Target Window**) |
| `Delete` | Open uninstall wizard for selection |
| `Esc` | Cancel **Target Window** or close active modal |

### CLI

Run `rbu --help` or `rbu <command> --help` for full options.

```powershell
# List and filter installed apps
rbu list --source winget --filter git

# Filter by drive; optionally include lazy-loaded Windows components and updates
rbu list --drive D:\ --json
rbu list --include-features --include-updates

# Preview an uninstall without making changes
rbu uninstall "winget:Git.Git" --dry-run

# Quiet uninstall with restore point and leftover cleanup
rbu uninstall "winget:Git.Git" --quiet --restore-point --remove-junk good
# Review the dry run before including settings and personal files.
rbu uninstall "winget:Git.Git" --dry-run --remove-junk good --include-app-data

# Register locked leftovers for deletion at next reboot (elevated, requires --remove-junk)
rbu uninstall "winget:Git.Git" --quiet --remove-junk good --delete-on-reboot

# Run a reusable .rbul preset (preview first)
rbu uninstall --preset .\cleanup.rbul --dry-run --json

# Import a read-only .bcul list; --dry-run shows detected Installer Quirks
rbu uninstall --preset .\other-pc.bcul --dry-run

# Maintenance utilities
rbu scan-junk "winget:Git.Git"
rbu dead-registry --dry-run
rbu program-files --remove --dry-run
rbu startup list
rbu self-clean --dry-run
rbu export apps.json
rbu restore-point create --description "before cleanup"
rbu update --check
```

**Exit codes:** `0` success · `1` failure/aborted · `2` usage error · `3` partial success · `4` reboot required.

### Reviewing leftovers and restoring startup entries

Use the leftover finder to search by application name after the app is gone.
Clear a checkbox to keep a specific file. RBU skips folders it cannot fully
list. Use **Open folder** to inspect them in Explorer. On the command line,
`--remove-junk` keeps application data unless you add `--include-app-data`.
The confidence threshold and shared path checks still apply.

Before removing a startup entry, RBU saves a copy under
`%LOCALAPPDATA%\rbu\startup-backups`. Removal stops if the copy fails.
Keep these files private. They can contain command arguments. Each backup
has an `entry.txt` with the original location and enabled state.

- For Run or RunOnce, inspect `entry.reg` and use the import command in
  its comment to restore the original registry view.
- For a scheduled task, import `task.xml` in the original Task Scheduler
  folder. You may need to recreate the folder or supply account credentials.
- For a Startup file, copy `item.bin` back to the exact path in `entry.txt`,
  including the disabled suffix if present.

## Building from Source

Requires Windows 10/11, Rust 1.92+ (MSVC), Visual Studio 2022 C++ Build Tools + Windows SDK, and Inno Setup 6.3+ (optional, for installers).

```powershell
git clone -b development https://github.com/winters27/RBU-Rust-Bulk-Uninstaller.git
cd RBU-Rust-Bulk-Uninstaller

cargo build --release
cargo test --workspace
```

Binaries are written to `target\release\rbu-gui.exe` and `target\release\rbu.exe`. To build release packages into `dist\`:

```powershell
.\scripts\package.ps1 -Target x86_64-pc-windows-msvc
.\scripts\build-installer.ps1 -Target x86_64-pc-windows-msvc
```

---

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
