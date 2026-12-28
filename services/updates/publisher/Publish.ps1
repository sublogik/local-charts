#Requires -Version 7.2
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){2}$')][string]$Version,
    [Parameter(Mandatory)][ValidatePattern('^[0-9A-Fa-f]{64}$')][string]$Sha256,
    [switch]$CheckOnly
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/Signer.ps1"
if ($Version.Split('.') | Where-Object { [int]$_ -gt 65535 }) { throw 'Invalid stable version.' }
$repository = 'sublogik/local-charts'
$tag = 'v' + $Version
$expected = "https://github.com/$repository/releases/download/$tag/Local-Charts-Setup.exe"
$release = Invoke-RestMethod -Uri "https://api.github.com/repos/$repository/releases/latest" -Headers @{ Accept = 'application/vnd.github+json' } -MaximumRedirection 0 -TimeoutSec 20
if ($release.tag_name -cne $tag -or $release.prerelease -ne $false -or $release.draft -ne $false -or $release.html_url -cne "https://github.com/$repository/releases/tag/$tag") {
    throw 'Release is not the public latest stable.'
}
$files = @($release.assets | Where-Object { $_.name -ceq 'Local-Charts-Setup.exe' })
if ($files.Count -ne 1 -or $files[0].browser_download_url -cne $expected -or $files[0].state -cne 'uploaded' -or $files[0].size -le 0 -or $files[0].digest -ine ('sha256:' + $Sha256)) {
    throw 'Installer name, download URL, state or SHA-256 mismatch.'
}
$signer = Open-NoticeSigner
try {
    $key = [Convert]::ToBase64String($signer.ExportSubjectPublicKeyInfo())
    if (!(Get-Content -Raw -LiteralPath "$PSScriptRoot/../src/publisher.ts").Contains("'$key'")) { throw 'The active publisher key differs.' }
    if ($CheckOnly) { Write-Output "Verified $tag and local signer. No announcement sent."; return }
    $signature = Get-NoticeSignature $signer $Version
} finally {
    $signer.Dispose()
}
$reply = Invoke-WebRequest -Uri 'https://local-charts-updates.sublogik.workers.dev/v1/windows/stable' -Method Post -Headers @{
    'X-Release-Version' = $Version
    'X-Release-Signature' = $signature
} -MaximumRedirection 0 -TimeoutSec 25
switch ($reply.StatusCode) {
    201 { Write-Output "Announced $tag" }
    204 { Write-Output "$tag was already announced" }
    default { throw 'Unexpected status from the release channel.' }
}
