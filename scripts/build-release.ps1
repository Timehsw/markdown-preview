$ErrorActionPreference = "Stop"

# Ensure cargo bin is available in this session
if (Test-Path "$env:USERPROFILE\.cargo\bin") {
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
}

$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $distDir = Join-Path $root "dist"
    New-Item -ItemType Directory -Force -Path $distDir | Out-Null

    Write-Output "=== [1/4] 编译主程序 MarkLite.exe (Release) ==="
    cargo build --locked --release --bin MarkLite
    if ($LASTEXITCODE -ne 0) { throw "MarkLite 编译失败" }

    $mainExe = Join-Path $root "target\release\MarkLite.exe"
    $gzPath = Join-Path $root "target\MarkLite.exe.gz"

    Write-Output "=== [2/4] GZip 压缩主程序供安装器内嵌 ==="
    $inStream = [System.IO.File]::OpenRead($mainExe)
    $outStream = [System.IO.File]::Create($gzPath)
    $gzip = New-Object System.IO.Compression.GZipStream($outStream, [System.IO.Compression.CompressionLevel]::Optimal)
    $inStream.CopyTo($gzip)
    $gzip.Dispose()
    $outStream.Dispose()
    $inStream.Dispose()

    Write-Output "=== [3/4] 编译安装器 MarkLite-Setup.exe (Release) ==="
    cargo build --locked --release --bin MarkLite-Setup --features installer
    if ($LASTEXITCODE -ne 0) { throw "MarkLite-Setup 编译失败" }

    $setupExe = Join-Path $root "target\release\MarkLite-Setup.exe"

    Write-Output "=== [4/4] 复制交付物到 dist/ ==="
    Copy-Item $mainExe (Join-Path $distDir "MarkLite.exe") -Force
    Copy-Item $setupExe (Join-Path $distDir "MarkLite-Setup.exe") -Force
    # Retain MarkLite release assets for installed clients and their updater.
    Copy-Item $mainExe (Join-Path $distDir "DuoLeaf.exe") -Force
    Copy-Item $setupExe (Join-Path $distDir "DuoLeaf-Setup.exe") -Force

    $mainSize = [math]::Round((Get-Item (Join-Path $distDir "MarkLite.exe")).Length / 1MB, 2)
    $setupSize = [math]::Round((Get-Item (Join-Path $distDir "MarkLite-Setup.exe")).Length / 1MB, 2)
    $gzSize = [math]::Round((Get-Item $gzPath).Length / 1MB, 2)

    Write-Output "构建完成！"
    Write-Output "  - dist\MarkLite.exe       : $mainSize MB"
    Write-Output "  - target\MarkLite.exe.gz  : $gzSize MB"
    Write-Output "  - dist\MarkLite-Setup.exe : $setupSize MB"
} finally {
    Pop-Location
}
