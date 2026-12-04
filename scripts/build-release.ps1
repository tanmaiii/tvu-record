$ErrorActionPreference = 'Stop'
$projectRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw 'Cargo is missing. Install Rust (MSVC), then reopen PowerShell.'
}

# Download once; subsequent builds reuse the local CLI and model.
& (Join-Path $PSScriptRoot 'setup-whisper.ps1')

Push-Location $projectRoot
try {
    cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed ($LASTEXITCODE)." }

    $releaseFolder = Join-Path $projectRoot 'target/release'
    $runtimeDestination = Join-Path $releaseFolder 'runtime/whisper/Release'
    $modelDestination = Join-Path $releaseFolder 'models'
    New-Item -ItemType Directory -Force $runtimeDestination, $modelDestination | Out-Null
    # Include all companion DLLs, not only whisper-cli.exe.
    Get-ChildItem -LiteralPath (Join-Path $projectRoot 'runtime/whisper/Release') |
        Copy-Item -Destination $runtimeDestination -Recurse -Force
    Copy-Item -LiteralPath (Join-Path $projectRoot 'models/ggml-base.bin') -Destination $modelDestination -Force

    Write-Host "Build complete: $releaseFolder"
    Write-Host 'To distribute, copy rust-recorder.exe together with the runtime and models folders.'
} finally {
    Pop-Location
}
