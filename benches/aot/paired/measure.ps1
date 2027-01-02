#requires -Version 7
param(
    [Parameter(Mandatory)] [string] $Packages,
    [ValidateRange(1,100)] [int] $Pairs = 10,
    [ValidateRange(1,100)] [double] $MaxBefore = 15,
    [ValidateRange(1,100)] [double] $MaxDuring = 25
)
$ErrorActionPreference = 'Stop'
if (![Environment]::Is64BitProcess -or !$IsWindows) { throw 'Use x64 PowerShell on Windows' }
Add-Type -TypeDefinition (Get-Content -Raw "$PSScriptRoot/../../comparison/tools/Measure.csx")
Add-Type -TypeDefinition (Get-Content -Raw "$PSScriptRoot/Cold.csx")
$apps = (Get-Content -Raw "$Packages/packages.json" | ConvertFrom-Json).packages
if ($apps.Count -ne 6) { throw 'Expected six published packages' }
$dir = (New-Item -ItemType Directory -Path "$Packages/run-$([guid]::NewGuid())").FullName
Write-Host $dir
$rows = @()

function Get-Load($before) {
    $after = [MeasurePid]::SystemCpu()
    [Math]::Round(100 * (1 - ($after[0] - $before[0]) / ($after[1] - $before[1])), 2)
}

function Wait-Quiet {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        $before = [MeasurePid]::SystemCpu()
        Start-Sleep -Seconds 1
        $load = Get-Load $before
        if ($load -lt $MaxBefore) { return $load }
    } while ($clock.Elapsed.TotalMinutes -lt 3)
    throw "System CPU stayed above $MaxBefore%"
}

function Wait-Phase($proc, $phase) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (!$proc.HasExited -and $clock.Elapsed.TotalSeconds -lt 30) {
        $title = [string][MeasurePid]::FindTitle('Pair ', $proc.Id)
        if ($title.StartsWith('Pair error')) { throw $title }
        if ($title.StartsWith("Pair $phase ")) { return $title.Substring(6 + $phase.Length) | ConvertFrom-Json }
        Start-Sleep -Milliseconds 20
    }
    throw "No $phase from $($proc.Id), last title $title"
}

function Measure-Launch($exe, $data, $warm) {
    $info = [Diagnostics.ProcessStartInfo]::new($exe)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = Split-Path $exe
    foreach ($key in @($info.Environment.Keys)) {
        if ($key -match '^(SK_|REDJS_|MIMALLOC_)') { [void]$info.Environment.Remove($key) }
    }
    $info.Environment['SK_WINDOW_FOCUS'] = 'never'
    $info.Environment['SK_SINGLE_INSTANCE'] = '0'
    $info.Environment['SK_DATA_DIR'] = $data
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $proc = [Diagnostics.Process]::Start($info)
    try {
        $ms = [MeasurePid]::WaitReady($clock, 15000, $proc.Id)[1]
        if ($ms -lt 0) { throw "No usable frame from $exe $([MeasurePid]::FindTitle('', $proc.Id))" }
        $result = @{ launchMs = $ms; hardFaults = [Cold]::HardFaults($proc.Id) }
        if ($warm) {
            $active = Wait-Phase $proc active
            $result.geometry = $active.geometry
            $result.patterns = @($active.patternA, $active.patternB)
            $result.activeUs = $active.samples
            $memory = foreach ($i in 1..11) {
                Start-Sleep -Milliseconds 100
                $mem = [MeasurePid]::Mem($proc.Id)
                if (!$mem[0] -or !$mem[2]) { throw 'Missing process memory sample' }
                [pscustomobject]@{ ws = $mem[0]; private = $mem[2] }
            }
            $result.steadyWs = ($memory.ws | Sort-Object)[5]
            $result.steadyPrivate = ($memory.private | Sort-Object)[5]
            $result.idleUs = @(Wait-Phase $proc idle)
            foreach ($samples in $result.activeUs, $result.idleUs) {
                if ($samples.Count -ne 144 -or ($samples | Measure-Object -Minimum).Minimum -le 0) {
                    throw "Incomplete frame trace $samples"
                }
            }
            $proc.Refresh()
            $result.peakWs = $proc.PeakWorkingSet64
        }
        return $result
    } finally {
        if (!$proc.HasExited) { $proc.Kill($true); $proc.WaitForExit() }
        $proc.Dispose()
    }
}

function Measure-Variant($variant, $round, $attempt) {
    $app = $variant.app
    $engine = $variant.engine
    $install = (New-Item -ItemType Directory -Path "$dir/$round-$app-$engine-$attempt").FullName
    $cpuBefore = Wait-Quiet
    foreach ($file in $variant.files) {
        $destination = Join-Path $install $file.name
        [void][IO.Directory]::CreateDirectory((Split-Path $destination))
        [Cold]::Copy((Join-Path (Split-Path $variant.exe) $file.name), $destination)
    }
    $exe = Join-Path $install (Split-Path -Leaf $variant.exe)
    $data = "$install-data"
    $before = [MeasurePid]::SystemCpu()
    $first = Measure-Launch $exe $data $false
    if ($engine -eq 'jsc') {
        $cache = @(Get-ChildItem -LiteralPath "$data/cache/jsc" -Filter *.bc -File)
        if ($cache.Count -ne 1) { throw "Missing bytecode after first launch" }
        $first.bytecodeBytes = $cache[0].Length
        $written = $cache[0].LastWriteTimeUtc
    }
    $warm = Measure-Launch $exe $data $true
    if ($engine -eq 'jsc' -and (Get-Item -LiteralPath $cache[0].FullName).LastWriteTimeUtc -ne $written) {
        throw "Bytecode was regenerated on warm launch"
    }
    $cpu = Get-Load $before
    Write-Host "$round $app $engine CPU $cpu% faults $($first.hardFaults)/$($warm.hardFaults)"
    if ((Split-Path $install) -eq $dir) { Remove-Item -LiteralPath $install -Recurse -Force }
    [pscustomobject]@{
        round = $round; app = $app; engine = $engine; attempt = $attempt
        cpuBefore = $cpuBefore; cpu = $cpu; first = $first; warm = $warm
    }
}

foreach ($round in 1..$Pairs) {
    foreach ($app in 'vue','svelte','sequencer') {
        $variants = @($apps | Where-Object app -eq $app)
        if ($round % 2 -eq 0) { [array]::Reverse($variants) }
        foreach ($attempt in 1..3) {
            $pair = foreach ($variant in $variants) { Measure-Variant $variant $round $attempt }
            if ($pair.Count -ne 2 -or $pair[0].warm.geometry -ne $pair[1].warm.geometry -or
                ($pair[0].warm.patterns -join ',') -ne ($pair[1].warm.patterns -join ',')) { throw "$app rendering differs" }
            if (![bool]($pair | Where-Object cpu -gt $MaxDuring)) { break }
            $pair | ConvertTo-Json -Depth 6 | Set-Content "$dir/busy-$round-$app-$attempt.json"
            if ($attempt -eq 3) { throw "System CPU exceeded $MaxDuring%, repeat on a quiet machine" }
        }
        $rows += $pair
        $rows | ConvertTo-Json -Depth 6 | Set-Content "$dir/results.json"
    }
}
bun "$PSScriptRoot/report.ts" $dir
if ($LASTEXITCODE) { throw "Unable to summarize $dir" }
