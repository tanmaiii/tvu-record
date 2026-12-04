param(
    [ValidateRange(1, 12)][int]$Hours = 4,
    [ValidateRange(1, 30)][int]$SegmentMinutes = 15
)
$previousSoak = $env:RUST_RECORDER_SOAK_SECONDS
$previousSegment = $env:RUST_RECORDER_SEGMENT_SECONDS
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $env:RUST_RECORDER_SOAK_SECONDS = [string]($Hours * 3600)
    $env:RUST_RECORDER_SEGMENT_SECONDS = [string]($SegmentMinutes * 60)
    Write-Host "Recording up to two monitors and default system audio for $Hours hours. Outputs: target/soak-smoke-*"
    cargo test --locked rotates_real_recordings_and_recovers_a_finalized_segment -- --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw 'Long recording test failed; keep the session folder for recovery.' }
}
finally {
    $env:RUST_RECORDER_SOAK_SECONDS = $previousSoak
    $env:RUST_RECORDER_SEGMENT_SECONDS = $previousSegment
    Pop-Location
}
