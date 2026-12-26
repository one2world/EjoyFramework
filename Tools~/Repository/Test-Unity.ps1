[CmdletBinding()]
param([string]$Editor = $env:UNITY_EDITOR)

$ErrorActionPreference = 'Stop'
if (!$Editor -or !(Test-Path -LiteralPath $Editor -PathType Leaf)) {
    throw 'Set UNITY_EDITOR to the Unity editor executable.'
}
$project = (Resolve-Path "$PSScriptRoot/../../Tests~/Unity").Path
$results = Join-Path $project 'TestResults'
New-Item -ItemType Directory -Force -Path $results | Out-Null

function Invoke-UnityTests([string]$Name, [string]$Platform, [string[]]$Filters) {
    $report = Join-Path $results "$Name.xml"
    $log = Join-Path $results "$Name.log"
    if (Test-Path $report) { Remove-Item -LiteralPath $report }
    $options = @('-batchmode', '-nographics', '-projectPath', $project, '-logFile', $log,
                 '-runTests', '-testPlatform', $Platform, '-testResults', $report)
    if ($Filters) { $options += @('-testFilter', ($Filters -join ';')) }
    & $Editor @options | Out-Host
    if ($LASTEXITCODE -ne 0 -or !(Test-Path $report)) {
        Get-Content $log -Tail 50
        throw "$Name did not finish successfully. See $log"
    }
    $run = ([xml](Get-Content $report -Raw)).'test-run'
    Write-Host "$Name passed=$($run.passed) failed=$($run.failed) skipped=$($run.skipped)"
    if ($run.result -notin @('Passed', 'Skipped:Ignored') -or [int]$run.passed -lt 1 -or [int]$run.failed -or [int]$run.inconclusive) {
        throw "Unexpected result in $report"
    }
    foreach ($filter in $Filters) {
        if (!$run.SelectSingleNode(".//test-case[@result='Passed' and contains(@fullname,'$filter')]")) {
            throw "No passing test for $filter in $report"
        }
    }
}

Invoke-UnityTests EditMode EditMode
Invoke-UnityTests PlayMode PlayMode
Invoke-UnityTests Integration EditMode @(
    'BundleLeaseTests', 'ContentStoreTests', 'LocalhostRoundTrip_ClientAndServerExchangeBytes',
    'Send_RejectsOversizeBeforeFraming', 'SocketHelper_Reconnect'
)
