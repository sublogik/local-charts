# Make one neutral installer for sharing. The optional personal installer stays in target/.
[CmdletBinding()]
param(
    [string] $Compiler,
    [string] $Unpacker,
    [ValidateRange(1,32)] [int] $Jobs = 2,
    [switch] $Personal,
    [switch] $StageOnly,
    [switch] $Development
)
$ErrorActionPreference = 'Stop'
if ($Development) {
    if ($Personal) { throw 'A development installer uses the provider picker.' }
    $StageOnly = $true
}

function Get-SourceTree {
    $dirty = @(git -c core.safecrlf=false status --porcelain=v1 --untracked-files=all)
    if ($LASTEXITCODE -ne 0 -or $dirty.Count) {
        throw 'Build the installer from a clean local Git commit so the archive matches the executable.'
    }
    $id = git rev-parse --verify 'HEAD^{tree}'
    if ($LASTEXITCODE -ne 0 -or $id -notmatch '^[0-9a-f]{40,64}$') { throw 'Cannot identify the source tree.' }
    return $id
}

function Get-SetupTool([string] $Override, [string] $Name, [string[]] $Candidates) {
    if ($Override) { return (Get-Item -LiteralPath $Override -ErrorAction Stop).FullName }
    $command = Get-Command -Name $Name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($command) { return $command.Source }
    foreach ($candidate in $Candidates) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) { return (Get-Item -LiteralPath $candidate).FullName }
    }
    throw "Cannot find $Name. See packaging/windows/local-charts.md."
}

function Confirm-SetupFiles([string] $Unpacked, [string] $App, [string] $Zip) {
    # Deliberately separate from the Inno file list. An extra installer file must fail verification.
    $expected = @{
        'Local Charts.exe' = $App
        'Local-Charts-Source.zip' = $Zip
        'WINDOWS.md' = 'WINDOWS.md'
        'LICENSE.md' = 'LICENSE.md'
        'licenses\FONTS.md' = 'assets\fonts\README.md'
        'licenses\YAHOO.md' = 'crates\market\src\yahoo\NOTICE.md'
    }
    foreach ($page in 'stock-data-sources','stock-screener','chart-paste','indicator-templates','performance','privacy','interactive-brokers','windows-shortcuts','economic-events','snapshots') {
        $expected["docs\$page.md"] = "docs\$page.md"
    }
    foreach ($image in 'windows-shortcut-remap','windows-symbol-search','windows-performance','windows-calendar','windows-calendar-filters','windows-camera') {
        $expected["docs\images\$image.png"] = "docs\images\$image.png"
    }
    foreach ($font in 'Inter','JetBrainsMono','NotoSansSymbols2','NotoSansSC','NotoSansDevanagari') {
        $expected["licenses\OFL-$font.txt"] = "assets\fonts\OFL-$font.txt"
    }
    # innounp also writes a reconstructed manifest beside {app}. It is a
    # report from the inspection tool, never a file destined for the user.
    $report = Join-Path $Unpacked 'install_script.iss'
    $manifest = Get-Content -LiteralPath $report -Raw
    foreach ($line in @('AppName=Local Charts','PrivilegesRequired=lowest',
        'DefaultDirName={localappdata}\Programs\Local Charts',
        'Name: "{userprograms}\Local Charts"; Filename: "{app}\Local Charts.exe"',
        'IconFilename: "{app}\Local Charts.exe"', 'skipifsilent')) {
        if (-not $manifest.Contains($line)) { throw "Missing installer setting $line" }
    }
    $all = @(Get-ChildItem -LiteralPath $Unpacked -File -Force -Recurse | Where-Object { $_.FullName -ne $report })
    if ($all.Count -ne $expected.Count) { throw "Found $($all.Count) files. Expected $($expected.Count)." }
    $program = Join-Path $Unpacked '{app}'
    foreach ($pair in $expected.GetEnumerator()) {
        $copy = Join-Path $program $pair.Key
        $actualHash = (Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash
        $inputHash = (Get-FileHash -LiteralPath $pair.Value -Algorithm SHA256).Hash
        if ($actualHash -ne $inputHash) { throw "Incorrect installer content for $($pair.Key)" }
    }
    Write-Output "Verified all $($expected.Count) installed files against their SHA-256 hashes."
}

Push-Location -LiteralPath $PSScriptRoot
try {
    $tree = Get-SourceTree
    $iscc = Get-SetupTool $Compiler 'ISCC.exe' @(
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
        (Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Inno Setup 6\ISCC.exe'),
        (Join-Path $PSScriptRoot 'target\installer-tools\portable\{app}\ISCC.exe')
    )
    $innounp = Get-SetupTool $Unpacker 'innounp.exe' @()
    $payload = (New-Item -ItemType Directory -Force -Path 'target\share-payload').FullName
    $zip = Join-Path $payload 'Local-Charts-Source.zip'
    $file = if ($Development) { 'Local-Charts-Development-Setup.exe' } elseif ($Personal) { 'Local-Charts-Personal.exe' } else { 'Local-Charts-Setup.exe' }
    $app = if ($Personal) { 'dist\Local Charts.exe' } else { Join-Path $payload 'Local Charts.exe' }
    $setup = Join-Path $PSScriptRoot "target\installer-output\$file"
    $test = (New-Item -ItemType Directory -Path ("target\installer-verification\" + [Guid]::NewGuid().ToString('N'))).FullName
    $script = Join-Path $PSScriptRoot 'packaging\windows\local-charts.iss'
    $checker = Join-Path $PSScriptRoot 'packaging\windows\Test-LocalPayload.ps1'
    & .\Build-LocalCharts.ps1 -Share:(-not $Personal) -Development:$Development -Jobs $Jobs
    if ((Get-SourceTree) -ne $tree) { throw 'Source changed during the build.' }
    # A tree argument (rather than a commit) avoids embedding the Git commit ID as a ZIP comment.
    git archive --format=zip "--output=$zip" $tree
    if ($LASTEXITCODE -ne 0) { throw 'Source export failed.' }
    & $checker -Binary $app -SourceArchive $zip -Personal:$Personal

    $version = (Get-Item -LiteralPath $app).VersionInfo.ProductVersion
    if ($version -notmatch '^(\d+\.\d+\.\d+)(?:-rc\.[1-9]\d*)?$') { throw 'Invalid product version.' }
    $flags = @('/Q', "/DAppVersion=$version", ("/DFileVersion=" + $Matches[1] + '.0'))
    if ($Personal) { $flags += '/DPersonal=1' }
    if ($Development) { $flags += '/DDevelopment=1' }
    & $iscc @flags $script
    if ($LASTEXITCODE -ne 0) { throw 'The installer compiler failed.' }
    if ((Get-Item -LiteralPath $setup).VersionInfo.ProductName.Trim() -ne 'Local Charts') {
        throw 'Incorrect installer identity.'
    }
    & $innounp -t -q -b $setup
    if ($LASTEXITCODE -ne 0) { throw 'The installer archive integrity check failed.' }
    & $innounp -x -q -b "-d$test" $setup
    if ($LASTEXITCODE -ne 0) { throw 'Installer inspection failed.' }
    Confirm-SetupFiles $test $app $zip
    $unpacked = Join-Path $test '{app}'
    $extras = @(Get-ChildItem -LiteralPath $unpacked -Recurse -File | Where-Object { $_.Extension -in '.md','.txt' } | ForEach-Object { $_.FullName })
    & $checker -Binary (Join-Path $unpacked 'Local Charts.exe') -SourceArchive (Join-Path $unpacked 'Local-Charts-Source.zip') -AdditionalFiles ($extras + $setup + (Join-Path $test 'install_script.iss')) -Personal:$Personal
    if ((Get-SourceTree) -ne $tree) { throw 'Source changed during packaging.' }

    if (-not $Personal -and -not $StageOnly) {
        $dist = (New-Item -Force -ItemType Directory -Path 'dist').FullName
        $share = Join-Path $dist $file
        Copy-Item -LiteralPath $setup -Destination $share -Force
        if ((Get-FileHash -LiteralPath $share).Hash -ne (Get-FileHash -LiteralPath $setup).Hash) {
            throw 'Installer copy did not verify.'
        }
        $setup = $share
    }
    Get-FileHash -LiteralPath $setup -Algorithm SHA256
} finally {
    Pop-Location
}
