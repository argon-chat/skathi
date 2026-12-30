#requires -Version 7
param(
    [Parameter(Mandatory)] [string] $Jsc,
    [Parameter(Mandatory)] [string] $Mini,
    [Parameter(Mandatory)] [string] $Out,
    [ValidateRange(1, 1000)] [int] $Runs = 3,
    [ValidateRange(1, 100)] [double] $MaxBusy = 15,
    [string] $Cli = "$PSScriptRoot/../../packages/cli/cli/sk.ts",
    [string] $Compiler = "$PSScriptRoot/../../tools/sk-aot/target/x86_64-pc-windows-msvc/release/sk-aot.exe"
)
$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $Out) { throw "Choose a fresh output directory: $Out" }
$Out = (New-Item -ItemType Directory -Path $Out).FullName
$config = Get-Content -Raw "$PSScriptRoot/app/sk.config.json" | ConvertFrom-Json -AsHashtable
$config.intl = 'invariant'
$config.publishSingleFile = $true
$config.publishDevtools = $false
$config | ConvertTo-Json | Set-Content -LiteralPath "$Out/sk.config.json"

$variants = 'jit', 'mini'
$apps = @{}
foreach ($variant in $variants) {
    $workload = if ($variant -eq 'mini') { $Mini } else { $Jsc }
    $flag = if ($variant -eq 'jit') { '--no-aot' } else { '--aot' }
    $build = bun $Cli publish "$PSScriptRoot/app" --config "$Out/sk.config.json" --out "$Out/$variant" `
        --workload $workload --aot-compiler $Compiler $flag --json | ConvertFrom-Json
    if ($LASTEXITCODE -or !$build.exe -or ($variant -eq 'mini') -ne ($build.variant -in 'mini','mini-no-devtools') -or
        ($variant -ne 'jit') -ne [bool]$build.native) { throw "Unexpected $variant build" }
    $apps[$variant] = $build.exe
}

if (!('MeasurePid' -as [type])) {
    Add-Type -TypeDefinition (Get-Content -Raw "$PSScriptRoot/../comparison/tools/Measure.csx")
}

function Get-VueSystemLoad($before) {
    $after = [MeasurePid]::SystemCpu()
    [Math]::Round(100 * (1 - ($after[0] - $before[0]) / ($after[1] - $before[1])), 2)
}

function Wait-VueIdle {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        $before = [MeasurePid]::SystemCpu()
        Start-Sleep -Seconds 2
        $load = Get-VueSystemLoad $before
        if ($load -lt $MaxBusy) { return $load }
    } while ($clock.Elapsed.TotalMinutes -lt 3)
    throw "System CPU stayed above $MaxBusy% for three minutes"
}

function Measure-VueRounds([string] $exe) {
    $info = [Diagnostics.ProcessStartInfo]::new($exe)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = Split-Path $exe
    foreach ($key in @($info.Environment.Keys)) {
        if ($key -match '^(SK_|REDJS_|MIMALLOC_)') { [void]$info.Environment.Remove($key) }
    }
    $info.Environment['SK_WINDOW_FOCUS'] = 'never'
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $proc = [Diagnostics.Process]::Start($info)
    try {
        do {
            if ($proc.HasExited) { throw "Exited with code $($proc.ExitCode)" }
            $title = [MeasurePid]::FindTitle('AotBench {', $proc.Id)
            if ($title) { break }
            Start-Sleep -Milliseconds 100
        } while ($clock.Elapsed.TotalSeconds -lt 180)
        if (!$title) { throw "No result after 180 seconds" }
        $result = $title.Substring('AotBench '.Length) | ConvertFrom-Json
        if ($null -ne $result.error) { throw $result.error }
        if ($result.rows -ne 3000 -or $result.rounds.Count -ne 3) {
            throw "Incomplete run: $title"
        }
        foreach ($round in $result.rounds) {
            $sum = 0.0
            foreach ($key in 'create', 'update', 'reorder', 'computed', 'churn', 'clear', 'total') {
                if (($round.$key -isnot [double] -and $round.$key -isnot [long]) -or
                    ![double]::IsFinite($round.$key) -or $round.$key -le 0) {
                    throw "Invalid timing for $key in $title"
                }
                if ($key -ne 'total') { $sum += $round.$key }
            }
            if ([Math]::Abs($round.total - $sum) -gt 0.001) { throw "Incorrect total in $title" }
        }
        return $result
    } finally {
        if (!$proc.HasExited) { $proc.Kill($true); $proc.WaitForExit() }
        $proc.Dispose()
    }
}

$failed = @{}
for ($run = 1; $run -le $Runs; $run++) {
    foreach ($variant in $variants) {
        if ($failed.ContainsKey($variant)) { continue }
        $sample = [ordered]@{ app = $variant; run = $run; rows = 3000; system_cpu_before_pct = Wait-VueIdle }
        $before = [MeasurePid]::SystemCpu()
        try {
            $result = Measure-VueRounds $apps[$variant]
            $sample.rounds = $result.rounds
            Write-Host "$variant $run/$Runs (ms): $($result.rounds.total -join ', ')"
        } catch {
            $sample.error = $_.Exception.Message
            $failed[$variant] = $true
            Write-Warning "$variant $run/$Runs failed: $($sample.error)"
        }
        $sample.system_cpu_during_pct = Get-VueSystemLoad $before
        $sample | ConvertTo-Json -Depth 4 -Compress | Add-Content -LiteralPath "$Out/results.jsonl"
    }
    $variants = $variants[1], $variants[0]
}
if ($failed.Count) { throw "Failed variants: $($failed.Keys -join ', '). See $Out/results.jsonl" }
