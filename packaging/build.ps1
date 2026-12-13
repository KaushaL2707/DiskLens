$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot
$target = 'x86_64-pc-windows-msvc'
$base = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { '..\target' }
$bin = (New-Item -Force -ItemType Directory -Path (Join-Path $base "$target\release")).FullName
$rc = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\rc.exe" | Sort-Object FullName -Descending | Select-Object -First 1
$iscc = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe") |
    Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
if (!$rc -or !$iscc) { throw 'Windows SDK and Inno Setup 6 are required.' }

& $rc.FullName /nologo /fo "$bin\DiskLens.res" DiskLens.rc
if ($LASTEXITCODE) { throw 'Resource compilation failed.' }
$flags = @("--remap-path-prefix=$env:USERPROFILE=/build", "-Ctarget-feature=+crt-static")
$flags += "--remap-path-prefix=$((Resolve-Path -LiteralPath $base).Path)=/target"
if ($env:CARGO_HOME) { $flags += "--remap-path-prefix=$env:CARGO_HOME=/cargo" }
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
cargo rustc --locked --release --target $target --bin disklens -- -C "link-arg=$bin\DiskLens.res"
if ($LASTEXITCODE) { throw 'DiskLens build failed.' }
& $iscc /Qp "/DBinDir=$bin" DiskLens.iss
if ($LASTEXITCODE) { throw 'Setup compilation failed.' }
Get-FileHash -LiteralPath "$bin\DiskLens-Setup-x64.exe" -Algorithm SHA256
