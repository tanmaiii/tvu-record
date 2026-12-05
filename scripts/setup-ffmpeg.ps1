$ErrorActionPreference = 'Stop'
$projectRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$destination = Join-Path $projectRoot 'runtime/ffmpeg'
if (Test-Path -LiteralPath (Join-Path $destination 'bin/ffmpeg.exe')) { return }
New-Item -ItemType Directory -Force $destination | Out-Null
$release = Invoke-RestMethod 'https://api.github.com/repos/BtbN/FFmpeg-Builds/releases/latest'
$asset = $release.assets | Where-Object { $_.name -eq 'ffmpeg-n8.1-latest-win64-lgpl-8.1.zip' } | Select-Object -First 1
if (-not $asset) { throw 'FFmpeg Windows x64 LGPL package not found.' }
$archive = Join-Path $projectRoot 'runtime/ffmpeg-download.zip'
if (-not $asset.digest -or $asset.digest -notlike 'sha256:*') { throw 'FFmpeg download has no SHA256 digest.' }
$expected = $asset.digest.Substring(7)
$complete = (Test-Path -LiteralPath $archive) -and ((Get-Item -LiteralPath $archive).Length -eq $asset.size)
if ($complete -and (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant() -ne $expected) {
    Remove-Item -LiteralPath $archive
    $complete = $false
}
if (-not $complete) {
    $curl = Join-Path $env:SystemRoot 'System32/curl.exe'
    if (Test-Path -LiteralPath $curl) {
        & $curl --fail --location --retry 4 --retry-all-errors --continue-at - --output $archive $asset.browser_download_url
        if ($LASTEXITCODE -ne 0) { throw 'FFmpeg download interrupted. Run this script again to resume.' }
    } else {
        Invoke-WebRequest $asset.browser_download_url -OutFile $archive
    }
}
$actual = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actual -ne $expected) { throw 'FFmpeg checksum mismatch.' }
$unpack = Join-Path $projectRoot ('runtime/ffmpeg-unpack-' + [guid]::NewGuid().ToString('N'))
Expand-Archive -LiteralPath $archive -DestinationPath $unpack
$binary = Get-ChildItem -LiteralPath $unpack -Recurse -Filter ffmpeg.exe | Select-Object -First 1
if (-not $binary) { throw 'FFmpeg executable not found in archive.' }
$root = $binary.Directory.Parent.FullName
# Preserve the build's license, notices and documentation alongside its binaries.
Get-ChildItem -LiteralPath $root | Copy-Item -Destination $destination -Recurse -Force
@"
FFmpeg LGPL build (standalone subprocess, not linked into TVU Record).
Build asset: $($asset.browser_download_url)
SHA256: $actual
Build configuration and source retrieval scripts: https://github.com/FFmpeg-Builds/FFmpeg-Builds
FFmpeg source: https://github.com/FFmpeg/FFmpeg/tree/release/8.1
"@ | Set-Content -LiteralPath (Join-Path $destination 'BUILD-SOURCE.txt') -Encoding UTF8
Write-Host "FFmpeg installed: $destination"
