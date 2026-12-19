# Run the actual double-click entrypoint, then use each successful installer's
# original bytes. Never treat 'unavailable' as a passing GUI run.
$ErrorActionPreference = 'Stop'
$source = $PSScriptRoot
New-Item -ItemType Directory audit | Out-Null
Copy-Item "$source/*.py", "$source/install.cmd.in" -Destination audit
$cmd = [IO.File]::ReadAllLines("$source/Check-Hardware.cmd")
[IO.File]::WriteAllLines("$PWD/Check-Hardware.cmd", $cmd, [Text.Encoding]::ASCII)
Copy-Item Check-Hardware.cmd -Destination evidence

& .\Check-Hardware.cmd
$rc = $LASTEXITCODE
$runs = @(Get-ChildItem -Directory -Filter 'Hardware-*')
if ($runs.Count -ne 1) { throw 'Expected a single fresh measurement' }
$run = $runs[0].FullName
foreach ($file in 'capability.json', 'Results.zip', 'hwvirt', 'native-api') {
    if (Test-Path "$run/$file") { Copy-Item "$run/$file" -Destination evidence -Recurse }
}
if ($rc) { throw "Hardware launcher failed: $rc" }
& .\Check-Hardware.cmd "$run/Results.zip"
if ($LASTEXITCODE) { throw 'Offline receipt replay failed' }

$caps = Get-Content "$run/capability.json" -Raw | ConvertFrom-Json
$chosen = $null
foreach ($engine in 'hwvirt','native-api') {
    $result = $caps.$engine
    "$engine : $($result.status) $($result.reason) / guest checks: $($result.passed)" >> $env:GITHUB_STEP_SUMMARY
    if (!$chosen -and $result.status -eq 'PASS') { $chosen = $engine }
}
$launchers = @(Get-ChildItem "$run/Install-Accelerated-*.cmd" -File)
if (!$chosen) {
    if ($launchers.Count) { throw 'Unavailable engine generated launchers' }
    Write-Warning 'Host exposes no usable acceleration. No accelerated GUI checks counted.'
    exit 0
}
if ($launchers.Count -ne 2) { throw 'Missing accelerated desktop installer' }
$env:BERRY_ACCEL_DIR = $run
New-Item -ItemType Directory evidence/accelerated | Out-Null
Copy-Item "$run/Install-Accelerated-*.cmd" -Destination evidence/accelerated
$failed = @()
foreach ($mode in 'Large','Standard') {
    python -I -B -u "$source/desktop.py" --kit kit --sha256 $env:PLAN_SHA256 --engine $chosen --mode $mode --output "evidence/accelerated/$mode"
    if ($LASTEXITCODE -ne 0) { $failed += $mode }
}
if ($failed.Count) { throw "Accelerated GUI check failed: $failed" }
"GUI/Qt : $chosen / 16 checks passed" >> $env:GITHUB_STEP_SUMMARY
