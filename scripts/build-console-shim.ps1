# Windows 打包前编译控制台入口（windows/console-shim），放到 windows/bin/aicross.com，
# 由 NSIS 钩子与 WiX 片段装进安装目录。由 tauri.windows.conf.json 的 beforeBuildCommand 调用。
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$manifest = Join-Path $root 'windows/console-shim/Cargo.toml'
$targetDir = if ($env:CARGO_TARGET_DIR) { Join-Path $env:CARGO_TARGET_DIR 'aicross-console' } else { Join-Path $root 'windows/console-shim/target' }
cargo build --release --manifest-path $manifest --target-dir $targetDir
if ($LASTEXITCODE -ne 0) { throw "console shim build failed with exit code $LASTEXITCODE" }
$out = Join-Path $root 'windows/bin'
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item -Force (Join-Path $targetDir 'release/aicross-console.exe') (Join-Path $out 'aicross.com')
Write-Host "console shim -> $(Join-Path $out 'aicross.com')"
