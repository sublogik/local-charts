# Inspect only the proposed distribution. Never load the application's data or credential store.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Binary,
    [Parameter(Mandatory)] [string] $SourceArchive,
    [string[]] $AdditionalFiles = @(),
    # More words no public file may hold, beside this computer's paths and names.
    [string[]] $PrivateWords = @(),
    [switch] $Personal
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
. (Join-Path $PSScriptRoot 'PrivateText.ps1')
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path
$info = (Get-Item -LiteralPath $Binary).VersionInfo
$edition = if ($Personal) { 'Personal Gateway layout' } else { 'Provider selection at first launch' }
if ($info.ProductName -ne 'Local Charts' -or $info.FileDescription -ne 'Local Charts' -or
    $info.OriginalFilename -ne 'Local Charts.exe' -or $info.Comments -ne $edition) {
    throw 'The executable is for the wrong edition or has incorrect Windows branding.'
}
$markers = Get-PrivateMarkers $root $PrivateWords
$reader = [LocalCharts.PayloadReader]::new([string[]]$markers)
$exeReader = [LocalCharts.PayloadReader]::new([string[]]($markers + @(':\Users\', ':/Users/', ':\Documents and Settings\')))
foreach ($item in @($Binary) + $AdditionalFiles) {
    $stream = [IO.File]::OpenRead((Resolve-Path -LiteralPath $item).Path)
    try {
        $scan = if ($item -eq $Binary -or [IO.Path]::GetFileName($item) -eq 'Local Charts Alerts.exe') { $exeReader } else { $reader }
        if ($scan.Matches($stream)) { throw ('Build machine identifier found in ' + [IO.Path]::GetFileName($item)) }
    } finally { $stream.Dispose() }
}
$zip = [IO.Compression.ZipFile]::OpenRead((Resolve-Path -LiteralPath $SourceArchive).Path)
try {
    $required = @('Cargo.toml','Cargo.lock','src/main.rs','src/lib.rs','src/bin/degenview-alert-agent.rs','LICENSE.md','Build-LocalCharts.ps1',
        'Build-Installer.ps1','packaging/windows/local-charts.iss','packaging/windows/Test-LocalPayload.ps1',
        'packaging/windows/PrivateText.ps1')
    foreach ($name in $required) {
        if (-not $zip.GetEntry($name)) { throw "Missing source file $name" }
    }
    $count = 0
    foreach ($entry in $zip.Entries) {
        $name = $entry.FullName
        if ($name -match '(^/|\\|:|(^|/)(\.git|\.\.|\.env(\..*)?|target(-[^/]*)?|dist|node_modules|__pycache__)(/|$)|^local/|^docs/2\.0/)' -or
            $name -match '(^|/)(credentials?|secrets?|tokens?)\.(json|toml|txt|ini|ya?ml)$' -or
            $name -match '\.(sqlite3?(-.*)?|db|pem|key|pfx|p12|pdb|exe|lnk|dmp|zip|dll|bak|secret|token)$' -or
            ($name -match '\.log$' -and $name -notmatch '^crates/pine/src/tests/data/tradingview-[a-z0-9-]+\.log$')) {
            throw "Unexpected archive entry $name"
        }
        foreach ($marker in $markers) {
            if ($name.IndexOf($marker, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                throw 'Build machine identifier in an archive path.'
            }
        }
        if ($name.EndsWith('/')) { continue }
        $stream = $entry.Open()
        try {
            if ($reader.Matches($stream)) { throw "Build machine identifier in source file $name" }
        } finally { $stream.Dispose() }
        $count++
    }
    Write-Output "Checked $count source files and the $edition executable."
} finally { $zip.Dispose() }
