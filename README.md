# DiskLens

Find what’s taking up space on Windows, see what grew since the last scan, and review files before moving them to the Recycle Bin.

**[Download DiskLens for Windows x64](https://github.com/KaushaL2707/DiskLens/releases/latest/download/DiskLens-Setup-x64.exe)** · [Release notes and checksums](https://github.com/KaushaL2707/DiskLens/releases) · [Report an issue](https://github.com/KaushaL2707/DiskLens/issues)

## Install

1. Download **DiskLens-Setup-x64.exe** from the release above.
2. Run the installer on Windows 10 or 11 x64. It installs for your account and offers a Desktop shortcut.
3. Open **DiskLens** from Start or the Desktop. Select a drive or choose a folder.

The installer is unsigned. Windows may show an unknown publisher warning. Check the download source and compare the SHA-256 hash with the release notes before running it.

```powershell
Get-FileHash .\DiskLens-Setup-x64.exe -Algorithm SHA256
```

## Explore a scan

| View | What you can do |
| --- | --- |
| Treemap | Spot large folders by area. Select a folder to zoom in. |
| Folder contents | Compare sizes and browse the scan without rereading each folder. |
| Largest files | Inspect the 100 largest files in the current folder and its subfolders. |
| Changes | Compare folder sizes with the previous scan of the same location. |
| Duplicates | Run an optional content check and see the size of the extra copies. |
| Dev caches | Review supported developer caches for your Windows account without scanning a whole drive. |

Start with a normal user account. For full scans of a local NTFS drive, running as administrator can enable faster file table access. DiskLens falls back to parallel folder traversal when needed.

The size totals are logical file sizes. A hard-linked file can appear under several paths. Compression, sparse files, skipped items and filesystem overhead can also make the total differ from Windows drive usage.

## Clean up with review

- **One file** — Select the bin icon in **Folder contents** or **Largest files**. Check the full path and size before confirming.
- **Duplicate copies** — Choose **Duplicates → Find duplicates**. Files are grouped by size, sampled, hashed with BLAKE3 and compared byte for byte. Choose copies within one group and review which file will stay. DiskLens rechecks the copies and keeps at least one. Hard links, empty files and unavailable files are excluded.
- **Developer caches** — Choose **Dev caches**. DiskLens checks the standard locations for Gradle caches, Cargo downloads, npm, Yarn, pip, NuGet HTTP and hosted Dart/Flutter packages. Close builds and development tools first. Clearing caches can require downloads or slower rebuilds.

DiskLens requests the Windows Recycle Bin for reviewed items on local fixed drives. Cancel any Windows prompt for permanent deletion. Check the bin before emptying it. **Moving an item to the bin does not immediately free space.** If a file changes, is in use or is protected, cleanup may stop. Review the bin and **Rescan** to update the displayed totals.

## Local data

Scanning and duplicate detection run locally. DiskLens stores compressed folder names, paths, sizes and scan metadata in `%LOCALAPPDATA%\DiskLens\Snapshots`. Each successful comparison replaces the previous baseline for that location and scan method. DiskLens prunes older snapshots to a target of eight files and 32 MiB, keeping the newest baseline even if that one exceeds the target. Duplicate hashes stay in memory. Removing the snapshot files resets the comparison history.

To uninstall, select **DiskLens** in Windows Settings under installed apps. The snapshots can be removed separately.

## Build from source

Use Windows x64, the stable Rust MSVC toolchain, Visual Studio Build Tools with Desktop development with C++, and the Windows SDK. Run these commands from the repository root.

```powershell
cargo test --locked --release
cargo clippy --locked --release --all-targets -- -D warnings
cargo run --locked --release
```

The standard tests skip full-drive timing and live Recycle Bin checks. To run the Recycle Bin tests, use `cargo test --locked --release recycle_ -- --ignored`. They create disposable fixtures and send them to your actual Recycle Bin.

To build the installer, install Inno Setup 6 in its default location and run `powershell -File .\packaging\build.ps1`. The output is `target\x86_64-pc-windows-msvc\release\DiskLens-Setup-x64.exe` unless you set `CARGO_TARGET_DIR`.

## License

DiskLens is available under the [MIT license](LICENSE). See [third-party notices](THIRD-PARTY-NOTICES.txt) for dependency and font licenses.
