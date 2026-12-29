# Build Local Charts on Windows

For normal use, download the [Windows x64 installer](https://github.com/sublogik/local-charts/releases/latest/download/Local-Charts-Setup.exe). Building from source requires no account, provider configuration or market data.

## Requirements

- A Windows x64 machine, Git and PowerShell.
- [Rust](https://rustup.rs) 1.95 or newer with the x86_64-pc-windows-msvc target.
- [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with Desktop development with C++, the MSVC tools and a Windows SDK.

## Desktop build

From the checkout root, run these in PowerShell.

```powershell
.\Build-LocalCharts.ps1 -Share -Jobs 2
cargo test --locked -p local-charts-market-core --lib screener::
cargo test --locked -p local-charts --lib --features share-desktop -- --test-threads=2
```

The Windows executable is in `target\share-payload\Local Charts.exe`. The shareable build shows provider selection on a fresh profile. The script keeps a static Microsoft runtime, uses neutral build metadata and remaps local source and build paths. Lower the job count if you have limited memory.

Use the desktop script for this edition. Its main Cargo package is named `local-charts`. The optional personal variant selects a Gateway demo layout on first launch. The profile in either build belongs to the Windows user.

## Installer

The release version is in [packaging/windows/VERSION](packaging/windows/VERSION). Follow the [packaging guide](packaging/windows/local-charts.md) to install the compiler and verification tools. The build checks a clean source tree and compares each extracted file to the inputs. The final file is `dist\Local-Charts-Setup.exe`. A release goes through [one command](docs/agent-guides/releases-updates.md#local-charts-in-one-command), which also runs the complete tests.

## Further reading

[Windows user guide](WINDOWS.md) · [Privacy](docs/privacy.md) · [License and attribution](docs/licensing.md) · [Upstream DegenView](https://github.com/degenview/degenview)
