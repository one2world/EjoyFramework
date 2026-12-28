[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Main,
    [Parameter(Mandatory)][string]$Previous
)
$ErrorActionPreference = 'Stop'
$project = Join-Path $PSScriptRoot 'OperationCosts.csproj'
$work = Join-Path ([IO.Path]::GetTempPath()) ("operation-costs-" + [guid]::NewGuid())
$tiering = $env:DOTNET_TieredCompilation
$env:DOTNET_TieredCompilation = '0'
try {
    # Build once. Keep the SDK and compiler out of timed processes.
    $binaries = @{}
    foreach ($revision in 'main', 'previous', 'candidate') {
        $output = Join-Path $work $revision
        $options = @()
        if ($revision -eq 'main') { $options = @('-p:TaskBaseline=true', "-p:FrameworkRoot=$((Resolve-Path $Main).Path)") }
        if ($revision -eq 'previous') { $options = @("-p:FrameworkRoot=$((Resolve-Path $Previous).Path)") }
        dotnet build $project -c Release -o $output @options
        if ($LASTEXITCODE -ne 0) { throw "Build failed for $revision" }
        $binaries[$revision] = Join-Path $output 'OperationCosts.dll'
    }

    foreach ($revision in 'main', 'previous', 'candidate', 'candidate', 'previous', 'main') {
        Write-Host "Measuring $revision"
        $lines = dotnet $binaries[$revision]
        $lines | Write-Host
        if ($LASTEXITCODE -ne 0 -or $lines -notcontains 'COST end') { throw 'Benchmark did not complete' }
        if ($revision -eq 'candidate') {
            foreach ($case in 'single', 'singleAmbient') {
                if (!($lines -match "^COST False $case .* alloc=0 gc=0$")) {
                    throw "$case steady state allocated or triggered a collection"
                }
            }
        }
    }

    # The reference lacks single-consumer APIs. Never compare different ownership contracts.
    $cases = 'sync', 'suspend', 'worker', 'fan4', 'pair', 'handle', 'load', 'loadToken', 'loadChain', 'ambient'
    $ratios = @{}
    foreach ($case in $cases) { $ratios[$case] = @() }
    foreach ($round in 1..3) {
        $lines = dotnet $binaries['candidate'] --compare $binaries['main']
        $lines | Write-Host
        if ($LASTEXITCODE -ne 0 -or $lines -notcontains 'PAIR end') { throw 'Comparison did not complete' }
        foreach ($case in $cases) {
            $row = @($lines -match "^PAIR $case ")
            if ($row.Count -ne 1 -or $row[0] -notmatch ' ratio=([0-9.]+) ') { throw "Invalid comparison for $case" }
            $ratios[$case] += [double]$Matches[1]
        }
    }
    $failed = @()
    foreach ($case in $cases) {
        $ratio = ($ratios[$case] | Sort-Object)[1]
        Write-Host "GATE $case ratio=$ratio"
        if ($ratio -gt 1.10) { $failed += $case }
    }
    if ($failed.Count) { throw "More than 10% slower than main on $failed" }
}
finally {
    $env:DOTNET_TieredCompilation = $tiering
    if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force }
}
