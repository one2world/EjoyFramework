param([string]$RepositoryRoot = (Join-Path $PSScriptRoot '../..'))
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath $RepositoryRoot).Path
$files = @(& git -C $root -c core.quotepath=false ls-files --cached --others --exclude-standard | Sort-Object -Unique)
if ($LASTEXITCODE -ne 0) { throw 'Cannot enumerate package files.' }
$manifest = Get-Content -LiteralPath (Join-Path $root 'package.json') -Raw | ConvertFrom-Json
if ($manifest.name -ne 'com.ejoy.framework') { throw 'Unexpected package name.' }
if ($manifest.PSObject.Properties.Name -contains 'testables') { throw 'testables belongs in the test host manifest.' }
foreach ($required in @('Runtime', 'Editor', 'Tests', 'Samples~', 'Tools~', 'Server~', 'Tests~')) {
    if (-not (Test-Path -LiteralPath (Join-Path $root $required) -PathType Container)) { throw "Missing $required" }
}
$guids = @{}
# Empty folders survive local moves but are absent in a fresh Git package.
$entries = [System.Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
foreach ($file in $files) {
    $entry = $file
    while ($entries.Add($entry) -and $entry.Contains('/')) {
        $entry = $entry.Substring(0, $entry.LastIndexOf('/'))
    }
}
$orphans = @($files | Where-Object { $_.EndsWith('.meta') -and -not $entries.Contains($_.Substring(0, $_.Length - 5)) })
if ($orphans.Count) { throw "Orphan metadata: $($orphans -join ', ')" }
foreach ($file in $files) {
    $path = Join-Path $root $file
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing tracked input: $file" }
    if ($file -match '^(Runtime|Editor|Tests/(Editor|Runtime))/EjoyFramework\.[^/]+(/|\.meta$)') {
        throw "Redundant package prefix in directory: $file"
    }
    if ($file -match '(^|/)(Library|Temp|Logs|UserSettings|bin|obj|TestResults)/|\.(zip|7z|bundle|log)$') {
        throw "Generated or downloaded artifact in package: $file"
    }
    if ((Get-Item -LiteralPath $path -Force).Length -gt 100MB) { throw "Oversized package file: $file" }
    # These are the files Unity imports from the package, excluding optional samples and test hosts.
    $imported = $file -notmatch '(^|/)(\.[^/]+|[^/]+~)(/|$)'
    if ($imported -and $file -notlike '*.meta' -and -not (Test-Path -LiteralPath ($path + '.meta'))) {
        throw "Missing Unity metadata: $file"
    }
    if ($imported -and $file -like '*.meta') {
        $match = [regex]::Match((Get-Content -LiteralPath $path -Raw), '(?m)^guid: ([0-9a-f]{32})\s*$')
        if (-not $match.Success) { throw "Invalid Unity metadata: $file" }
        $guid = $match.Groups[1].Value
        if ($guids.ContainsKey($guid)) { throw "Duplicate GUID: $file and $($guids[$guid])" }
        $guids[$guid] = $file
    }
}
foreach ($file in $files | Where-Object { $_ -match '^(Tools~|Server~)/.+\.csproj$' }) {
    $project = Get-Item -LiteralPath (Join-Path $root $file)
    [xml]$xml = Get-Content -LiteralPath $project.FullName
    foreach ($item in $xml.SelectNodes('//Compile[@Include] | //ProjectReference[@Include]')) {
        foreach ($include in $item.Include.Split(';')) {
            $expanded = [regex]::Replace($include, '\$\((\w+)\)', {
                param($match)
                $key = $match.Groups[1].Value
                $value = $xml.SelectSingleNode("/Project/PropertyGroup/$key")
                if (!$value) { throw "Unknown project property $key in $file" }
                $value.InnerText
            })
            $path = Join-Path $project.DirectoryName $expanded
            if ($expanded.Contains('**/')) {
                $prefix, $filter = $expanded -split '\*\*/', 2
                $directory = Join-Path $project.DirectoryName $prefix
                if (!(Get-ChildItem -LiteralPath $directory -Filter $filter -File -Recurse)) { throw "Empty source tree in $file - $include" }
            } elseif (!(Test-Path -Path $path -PathType Leaf)) { throw "Missing input in $file - $include" }
        }
    }
}
$hostManifest = Get-Content -LiteralPath (Join-Path $root 'Tests~/Unity/Packages/manifest.json') -Raw | ConvertFrom-Json
if (@($hostManifest.testables) -notcontains 'com.ejoy.framework') { throw 'Test host does not enable package tests.' }
$hostLock = Get-Content -LiteralPath (Join-Path $root 'Tests~/Unity/Packages/packages-lock.json') -Raw | ConvertFrom-Json
$locked = $hostLock.dependencies.'com.ejoy.framework'.dependencies
if (-not $manifest.dependencies.'com.unity.modules.androidjni') {
    throw 'LanDiscovery requires com.unity.modules.androidjni in the framework package.'
}
foreach ($dependency in $manifest.dependencies.PSObject.Properties) {
    if ($locked.($dependency.Name) -ne $dependency.Value -or -not $hostLock.dependencies.($dependency.Name)) {
        throw "Refresh the Unity test host lock for $($dependency.Name)."
    }
}
Write-Output "Package policy passed: $($files.Count) files, $($guids.Count) imported GUIDs."
