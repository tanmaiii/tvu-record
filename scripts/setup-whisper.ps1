$ErrorActionPreference = 'Stop'
$projectRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$runtimeFolder = Join-Path $projectRoot 'runtime/whisper'
$modelFolder = Join-Path $projectRoot 'models'
New-Item -ItemType Directory -Force $runtimeFolder, $modelFolder | Out-Null
$archive = Join-Path $projectRoot 'runtime/whisper-v1.9.2.zip'
$executable = Join-Path $runtimeFolder 'Release/whisper-cli.exe'
if (-not (Test-Path -LiteralPath $executable)) {
    Invoke-WebRequest 'https://github.com/ggml-org/whisper.cpp/releases/download/v1.9.2/whisper-bin-x64.zip' -OutFile $archive
    Expand-Archive -LiteralPath $archive -DestinationPath $runtimeFolder -Force
}
$model = Join-Path $modelFolder 'ggml-base.bin'
if (-not (Test-Path -LiteralPath $model)) {
    $modelTemp = Join-Path $modelFolder 'ggml-base.bin.downloading'
    Invoke-WebRequest 'https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin' -OutFile $modelTemp
    if ((Get-Item -LiteralPath $modelTemp).Length -lt 100000000) { throw 'Whisper model download appears incomplete.' }
    Move-Item -LiteralPath $modelTemp -Destination $model
}
Write-Host "Whisper CLI: $executable"
Write-Host "Multilingual base model: $model"
Write-Host 'Enable audio recording and SRT export in Rust Recorder.'
