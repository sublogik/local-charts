# Local Charts on Windows

## Install or share

Send **Local-Charts-Setup.exe** on its own. The current local build is unsigned. Verify the download and SHA-256 digest with a trusted source before running it. Never send your profile, the development folder or a backup of your broker settings.

The installer runs for the current Windows user. It installs into `%LOCALAPPDATA%\Programs\Local Charts`. Click **Install**, then open **Local Charts** from the Start menu. The first-run provider picker asks each person to connect their own source. Indicator templates can be set up now or later. Press **F1** for setup, privacy, data coverage, charts and diagnostics.

Reinstall a newer build to update it. Close Local Charts first. Both editions use the same Windows installation and the same local profile for that Windows user. Switching editions preserves your charts and provider settings. No profile is bundled with the installer. Windows **Settings → Apps → Installed apps → Local Charts → Uninstall** removes the app, its shortcut and the bundled files. To remove saved credentials use the provider's **Forget** button before uninstalling. Uninstall keeps your profile by default. An explicit Yes during interactive uninstall requests permanent deletion of the profile and supported data provider sign-ins. Updates and silent uninstalls always preserve it.

In **Settings → About**, control background checks, downloads and installation on exit. With no saved preference, Local Charts checks GitHub shortly after startup and every 30 minutes while running, downloads stable releases and installs verified updates on exit. **Restart to update** reopens the app after setup. See the [Windows guide](../../WINDOWS.md#updates) and [privacy guide](../../docs/privacy.md).

## Rebuild

A Windows x64 build needs Git, the Rust toolchain with the MSVC target, the Windows SDK and C++ build tools described in [BUILDING.md](../../BUILDING.md). Packaging also needs [Inno Setup 6](https://jrsoftware.org/isdl.php) and [INNOUNP](https://www.rathlev-home.de/tools/prog-e.html#innounp) with support for the Setup version in use. The development tool versions used here are Inno Setup 6.7.4 and innounp 2.70.1.

Start with a clean checkout. For the bundled ZIP, extract it into an empty directory. Initialize a new local Git repository with `git init`, then `git add --force --all` and `git commit -m "Local Charts source"` **only in that freshly extracted directory**. The force option keeps the small text log fixtures used by the Pine unit tests. No remote is required.

Run PowerShell from the root of the checkout.

```powershell
.\Build-Installer.ps1 -Jobs 2
Get-FileHash -LiteralPath '.\dist\Local-Charts-Setup.exe' -Algorithm SHA256
```

If the tools are outside PATH, pass `-Compiler` and `-Unpacker` with the complete paths of ISCC.exe and innounp.exe. The scripts do not download a compiler, publish a release or install the program.

- **Default** builds the provider-neutral edition using `share-desktop` and verifies the installer before placing it in `dist`.
- **Personal** uses `-Personal` to select the default three-chart workspace and a localhost paper Gateway on a fresh profile. That installer stays under `target\installer-output`. It is for local use.
- **Development** uses `.\Build-Installer.ps1 -Development` for a local preview without changing the version. Look for `target\installer-output\Local-Charts-Development-Setup.exe`. The setup window and **Settings → About → Build Info** identify it as **development**. This option implies `-StageOnly`. Running the preview installer replaces the installed app and uses the same profile. Keep the preview separate from public downloads.
- **Stage only** uses `-StageOnly` to run the full set of packaging and extraction checks while keeping the resulting installer under `target\installer-output`. This leaves the copy under `dist` untouched.
- **Executable only** runs `.\Build-LocalCharts.ps1` without packaging. Add `-Share` to stage the neutral edition. The two editions use the same branding and data directory, so existing user settings survive.

## What the build checks

The build remaps local user, project and toolchain paths. The installer has an explicit file list. A second list in the build script verifies each extracted file against the build inputs. The checks fail on extra or mismatched files, a wrong executable edition, selected local identifiers or unexpected archive paths. The source ZIP comes from the matching Git tree, without history, remote configuration, build products or editor backups. It includes the original license, build scripts and project documentation.

These checks complement reviewing the tracked files. They do not certify an untrusted source tree or guarantee that someone has never committed sensitive information. Rebuilding at a different time or with different tools may change file hashes. The hash printed at the end identifies that particular installer.
