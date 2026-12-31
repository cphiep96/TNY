# Biên dịch giao diện (WASM) rồi nhúng vào một tệp tny.exe duy nhất.
# Dùng:  .\build.ps1          bản phát hành
#        .\build.ps1 -Dev     bản gỡ lỗi, biên dịch nhanh hơn
param([switch]$Dev)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"

if (-not (Get-Command dx -ErrorAction SilentlyContinue)) {
    throw 'Chưa có Dioxus CLI. Cài bằng: cargo install dioxus-cli --version 0.7.12 --locked'
}

# Giao diện dùng thư mục build riêng để không tranh khóa với máy chủ.
$env:CARGO_TARGET_DIR = "$PSScriptRoot\target-web"
$dxArgs = @('build', '--platform', 'web', '-p', 'tny-web')
if (-not $Dev) { $dxArgs += '--release' }
# dx không dọn tệp của lần build trước, nên xóa để không nhúng thừa vào tny.exe.
$public = "$PSScriptRoot\target-web\dx\tny-web\$(if ($Dev) { 'debug' } else { 'release' })\web\public"
if (Test-Path $public) { Remove-Item $public -Recurse -Force -Confirm:$false }
dx @dxArgs
if ($LASTEXITCODE) { throw 'Biên dịch giao diện thất bại.' }

$mode = if ($Dev) { 'debug' } else { 'release' }
if (-not (Test-Path "$public\index.html")) { throw "Không thấy $public\index.html" }
if (Test-Path dist) { Remove-Item dist -Recurse -Force -Confirm:$false }
Copy-Item $public dist -Recurse

Remove-Item Env:CARGO_TARGET_DIR
$cargoArgs = @('build', '-p', 'tny')
if (-not $Dev) { $cargoArgs += '--release' }
cargo @cargoArgs
if ($LASTEXITCODE) { throw 'Biên dịch máy chủ thất bại.' }
Write-Host "Xong: $PSScriptRoot\target\$mode\tny.exe"
