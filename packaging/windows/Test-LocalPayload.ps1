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
if (-not ('LocalCharts.PayloadReader' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.IO;
using System.Collections.Generic;

namespace LocalCharts {
    // Reuse one buffer for every ZIP entry. The overlap catches markers
    // spanning reads, including odd offsets in UTF-16 Windows resources.
    public sealed class PayloadReader {
        readonly Encoding latin = Encoding.GetEncoding(28591);
        readonly List<string> needles = new List<string>();
        readonly byte[] buffer = new byte[131072];
        int overlap;
        public PayloadReader(string[] markers) {
            foreach (string marker in markers) {
                if (String.IsNullOrWhiteSpace(marker)) continue;
                foreach (Encoding encoding in new [] { Encoding.UTF8, Encoding.Unicode }) {
                    string needle = latin.GetString(encoding.GetBytes(marker));
                    overlap = Math.Max(overlap, needle.Length - 1);
                    needles.Add(needle);
                }
            }
            if (overlap >= buffer.Length) throw new ArgumentException("Marker too long.");
        }
        public bool Matches(Stream stream) {
            int keep = 0, n;
            while ((n = stream.Read(buffer, keep, buffer.Length - keep)) != 0) {
                int count = keep + n;
                string window = latin.GetString(buffer, 0, count);
                foreach (string needle in needles) {
                    if (window.IndexOf(needle, StringComparison.OrdinalIgnoreCase) >= 0) return true;
                }
                keep = Math.Min(overlap, count);
                Buffer.BlockCopy(buffer, count - keep, buffer, 0, keep);
            }
            return false;
        }
    }
}
'@
}
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path
$info = (Get-Item -LiteralPath $Binary).VersionInfo
$edition = if ($Personal) { 'Personal Gateway layout' } else { 'Provider selection at first launch' }
if ($info.ProductName -ne 'Local Charts' -or $info.FileDescription -ne 'Local Charts' -or
    $info.OriginalFilename -ne 'Local Charts.exe' -or $info.Comments -ne $edition) {
    throw 'The executable is for the wrong edition or has incorrect Windows branding.'
}
$markers = @()
foreach ($path in @($env:USERPROFILE, $root, $env:LOCALAPPDATA, $env:APPDATA, $env:TEMP)) {
    if ($path -and $path.Length -gt 6) {
        $markers += $path, $path.Replace('\','/'), $path.Replace('\','\\')
    }
}
# Never print marker values or store them in the distribution.
if ($env:USERNAME.Length -ge 5 -and $env:USERNAME -notmatch '^(Administrator|Default|Public|Runner|Builder|Developer|Windows)$') {
    $markers += $env:USERNAME
}
if (Test-Path -LiteralPath (Join-Path $root '.git')) {
    $remote = if (@(git -C $root remote) -contains 'origin') { git -C $root remote get-url origin }
    if ($remote -match 'github\.com[/:]([^/]+)/([^/]+?)(?:\.git)?/?$' -and $Matches[1] -ne 'degenview' -and
        -not ($Matches[1] -eq 'sublogik' -and $Matches[2] -eq 'local-charts')) {
        $markers += $Matches[1] + '/' + $Matches[2]
        if ($Matches[1].Length -ge 7) { $markers += $Matches[1] }
    }
    $mail = git -C $root config --get user.email
    if ($mail -and $mail -notmatch '@example\.') { $markers += $mail }
}
$markers = @($markers + $PrivateWords | Select-Object -Unique)
$reader = [LocalCharts.PayloadReader]::new([string[]]$markers)
$exeReader = [LocalCharts.PayloadReader]::new([string[]]($markers + @(':\Users\', ':/Users/', ':\Documents and Settings\')))
foreach ($item in @($Binary) + $AdditionalFiles) {
    $stream = [IO.File]::OpenRead((Resolve-Path -LiteralPath $item).Path)
    try {
        $scan = if ($item -eq $Binary) { $exeReader } else { $reader }
        if ($scan.Matches($stream)) { throw ('Build machine identifier found in ' + [IO.Path]::GetFileName($item)) }
    } finally { $stream.Dispose() }
}
$zip = [IO.Compression.ZipFile]::OpenRead((Resolve-Path -LiteralPath $SourceArchive).Path)
try {
    $required = @('Cargo.toml','Cargo.lock','src/main.rs','src/lib.rs','LICENSE.md','Build-LocalCharts.ps1',
        'Build-Installer.ps1','packaging/windows/local-charts.iss','packaging/windows/Test-LocalPayload.ps1')
    foreach ($name in $required) {
        if (-not $zip.GetEntry($name)) { throw "Missing source file $name" }
    }
    $count = 0
    foreach ($entry in $zip.Entries) {
        $name = $entry.FullName
        if ($name -match '(^/|\\|:|(^|/)(\.git|\.\.|\.env(\..*)?|target(-[^/]*)?|dist|node_modules|__pycache__)(/|$)|^local/)' -or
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
