$ErrorActionPreference = 'Stop'
$projectRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
& (Join-Path $PSScriptRoot 'build-release.ps1')

$manifest = Get-Content -LiteralPath (Join-Path $projectRoot 'Cargo.toml') -Raw
$version = [regex]::Match($manifest, '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
if (-not $version) { throw 'Cannot read package version.' }
$packageName = "tvu-record-$version-windows-x64"
$dist = Join-Path $projectRoot 'dist'
$stage = Join-Path $projectRoot ("target/package-" + [guid]::NewGuid().ToString('N'))
$package = Join-Path $stage $packageName
New-Item -ItemType Directory -Force $dist, $package | Out-Null
$release = Join-Path $projectRoot 'target/release'
Copy-Item -LiteralPath (Join-Path $release 'tvu-record.exe') -Destination $package
Copy-Item -LiteralPath (Join-Path $release 'runtime'), (Join-Path $release 'models') -Destination $package -Recurse

$notices = Join-Path $package 'licenses'
New-Item -ItemType Directory -Force $notices | Out-Null
Invoke-WebRequest 'https://raw.githubusercontent.com/ggml-org/whisper.cpp/v1.9.2/LICENSE' -OutFile (Join-Path $notices 'whisper.cpp-LICENSE.txt')
Invoke-WebRequest 'https://raw.githubusercontent.com/openai/whisper/v20250625/LICENSE' -OutFile (Join-Path $notices 'whisper-model-LICENSE.txt')
@'
TVU Record - Windows 10/11 x64

Giai nen toan bo thu muc, sau do mo tvu-record.exe.
Giu runtime va models ben canh file exe. Khong can cai Rust.
Whisper CLI va model da kem theo; xuat SRT khong can Internet.
FFmpeg LGPL da kem theo trong runtime/ffmpeg de ghep hinh va tieng.
Bat Ghi am thanh va Xuat loi noi ra SRT truoc khi ghi.
Khi dung, doi luu/nhan dang hoan tat truoc khi dong ung dung.

Whisper CLI: https://github.com/ggml-org/whisper.cpp (v1.9.2)
Whisper model: https://huggingface.co/ggerganov/whisper.cpp (ggml-base.bin)
Whisper model origin: https://github.com/openai/whisper
Third-party license texts are included in licenses/.
'@ | Set-Content -LiteralPath (Join-Path $package 'READ-ME.txt') -Encoding UTF8

$zip = Join-Path $dist "$packageName.zip"
Compress-Archive -LiteralPath $package -DestinationPath $zip -Force
$hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
"$hash  $packageName.zip" | Set-Content -LiteralPath "$zip.sha256" -Encoding ASCII
Write-Host "Package ready: $zip"
