#Requires -Version 7.4
# One command from a finished change to a checked Windows installer.
#
#   pwsh tools/ship.ps1 1.10.0             everything up to a ready installer; nothing is published
#   pwsh tools/ship.ps1 1.10.0 -Publish    the same, then the public release and its announcement
#
# It stops at the first failure. Run the same command again to go on: a step already proven for the
# same source, compiler and settings is not repeated. No option leaves a test or a check out.
# docs/agent-guides/releases-updates.md ("Local Charts in one command") describes each step.
#
# Where this computer keeps its tools goes in local/ship.json (ignored by git) or in the file named
# by LOCAL_CHARTS_SHIP_SETTINGS; a parameter wins over the file.
[CmdletBinding()]
param(
    [Parameter(Mandatory, Position = 0)] [string] $Version,
    [switch] $Publish,
    [string] $Branch,       # the branch releases are cut from (main)
    [string] $Work,         # checkout, logs, proofs and results (target/ship); keep it between releases
    [string] $Compiler,     # ISCC.exe
    [string] $Unpacker,     # innounp.exe
    [string] $Jq,           # jq.exe
    [string] $Publisher,    # the announcement script, called with -Version, -Sha256 and -CheckOnly
    [string] $Intro,        # Markdown shown first on the release page
    [string] $Title,        # what the release is about, for its commit
    [int] $Jobs             # cargo jobs of each build (10)
)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$repository = 'sublogik/local-charts'
$features = 'share-desktop'
$installerName = 'Local-Charts-Setup.exe'
$source = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$clock = [Diagnostics.Stopwatch]::StartNew()
$times = [ordered]@{}

# ---------------------------------------------------------------- small helpers

function Say([string] $Text) { Write-Host ('[{0,6:n1} s] {1}' -f $clock.Elapsed.TotalSeconds, $Text) }

# Invoke-Git <folder> <git arguments>. No declared parameters: git's own -q or -c would be taken for them.
function Invoke-Git {
    $folder, $rest = $args
    $answer = @(git -C $folder @rest)
    if ($LASTEXITCODE -ne 0) { throw "git $($rest -join ' ') failed." }
    return $answer
}

function Get-Sha([string] $Path) { (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant() }

# Orders X.Y.Z and X.Y.Z-rc.N: a candidate comes before its own release.
function Get-VersionOrder([string] $Text) {
    if ($Text -notmatch '^(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})\.(0|[1-9]\d{0,4})(?:-rc\.([1-9]\d{0,4}))?$') {
        throw "'$Text' is not X.Y.Z or X.Y.Z-rc.N."
    }
    $candidate = if ($Matches[4]) { [int]$Matches[4] } else { 65535 }
    $numbers = [int]$Matches[1], [int]$Matches[2], [int]$Matches[3], $candidate
    if ($numbers | Where-Object { $_ -gt 65535 }) { throw "'$Text' has a number over 65535, which Windows cannot hold." }
    return [version]::new($numbers[0], $numbers[1], $numbers[2], $numbers[3])
}

function Find-Tool([string] $Given, [string] $Name, [string[]] $Places = @()) {
    if ($Given) {
        if (Test-Path -LiteralPath $Given -PathType Leaf) { return (Get-Item -LiteralPath $Given).FullName }
        throw "$Name is not at the path given for it."
    }
    $command = Get-Command -Name $Name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($command) {
        # Scoop puts a starter on PATH that stays the same when the program behind it changes.
        $starter = [IO.Path]::ChangeExtension($command.Source, '.shim')
        if ((Test-Path -LiteralPath $starter) -and (Get-Content -LiteralPath $starter -Raw) -match '(?m)^path\s*=\s*"?([^"\r\n]+)' -and
            (Test-Path -LiteralPath $Matches[1] -PathType Leaf)) { return (Get-Item -LiteralPath $Matches[1]).FullName }
        return $command.Source
    }
    foreach ($place in $Places) { if (Test-Path -LiteralPath $place -PathType Leaf) { return $place } }
    throw "$Name was not found. Name it in local/ship.json."
}

# tools/changelog.sh, whatever line endings the checkout gave it.
function Invoke-Changelog([string] $Folder, [string[]] $Arguments) {
    $script = [IO.File]::ReadAllText((Join-Path $Folder 'tools/changelog.sh')).Replace("`r", '')
    $temporary = Join-Path $Folder 'tools/.changelog.ship.sh'
    $old = @{ PATH = $env:PATH; GITHUB_REPOSITORY = $env:GITHUB_REPOSITORY }
    $encoding = [Console]::OutputEncoding
    try {
        [IO.File]::WriteAllText($temporary, $script)
        $env:PATH = (Split-Path $jqPath) + ';' + $env:PATH
        $env:GITHUB_REPOSITORY = $repository
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        $answer = @(& $sh $temporary.Replace('\', '/') @Arguments 2>&1)
        $code = $LASTEXITCODE
    } finally {
        [Console]::OutputEncoding = $encoding
        foreach ($name in $old.Keys) { [Environment]::SetEnvironmentVariable($name, $old[$name]) }
        Remove-Item -LiteralPath $temporary -Force -ErrorAction SilentlyContinue
    }
    if ($code -ne 0) { throw "tools/changelog.sh $($Arguments[0]) failed: $($answer -join "`n")" }
    return @($answer | Where-Object { $_ -isnot [Management.Automation.ErrorRecord] } | ForEach-Object { "$_".TrimEnd("`r") })
}

# ---------------------------------------------------------------- proofs

# A proof says that a step passed for one source tree, compiler, Cargo configuration and set of
# features. The tree holds this script and every other tool, so a change to a check asks for the check again.
function Get-Proof([string] $Step) {
    $path = Join-Path $proofs "$Step.json"
    if (-not (Test-Path -LiteralPath $path)) { return $null }
    $proof = Get-Content -LiteralPath $path -Raw | ConvertFrom-Json
    if ($proof.key -cne $key -or $proof.step -cne $Step) { return $null }
    return $proof
}

function Set-Proof([string] $Step, [hashtable] $Facts, [double] $Seconds) {
    $proof = [ordered]@{ step = $Step; key = $key; version = $Version; tree = $tree; commit = $commit; passed = (Get-Date).ToUniversalTime().ToString('o'); seconds = [math]::Round($Seconds, 1) }
    foreach ($name in $Facts.Keys) { $proof[$name] = $Facts[$name] }
    $path = Join-Path $proofs "$Step.json"
    # Written aside and moved, so a crash cannot leave half a proof.
    $proof | ConvertTo-Json | Set-Content -LiteralPath "$path.tmp"
    Move-Item -LiteralPath "$path.tmp" -Destination $path -Force
}

# The files a proof was given for must still be the ones on disk.
function Confirm-Files($Proof) {
    foreach ($file in $Proof.files.PSObject.Properties) {
        $path = Join-Path $results $file.Name
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { return $false }
        if ((Get-Sha $path) -cne $file.Value) {
            throw "$($file.Name) is not the file that was checked (its SHA-256 differs). Find out what changed it. To build it again, delete $results."
        }
    }
    return $true
}

function Confirm-Checkout {
    if ((Invoke-Git $checkout rev-parse HEAD) -cne $commit) { throw 'The release checkout moved to another commit.' }
    if (@(Invoke-Git $checkout status --porcelain --untracked-files=all).Count) { throw 'A step changed files of the release checkout.' }
}

# ---------------------------------------------------------------- 5. checks on the result

# Writes the release page and SHA256SUMS.txt, and checks everything a release would hold.
function Confirm-Results {
    $program = (Get-Item -LiteralPath $exe).VersionInfo
    $package = (Get-Item -LiteralPath $setup).VersionInfo
    $numbers = ($Version -split '-')[0] + '.0'
    foreach ($fact in @(
        @('product version', $program.ProductVersion, $Version), @('product name', $program.ProductName, 'Local Charts'),
        @('file version', "$($program.FileMajorPart).$($program.FileMinorPart).$($program.FileBuildPart).$($program.FilePrivatePart)", $numbers),
        @('installer product version', $package.ProductVersion.Trim(), $Version), @('installer product name', $package.ProductName.Trim(), 'Local Charts'),
        @('installer file version', $package.FileVersion.Trim(), $numbers)
    )) { if ($fact[1] -cne $fact[2]) { throw "The $($fact[0]) is '$($fact[1])', not '$($fact[2])'." } }

    # The release page: the notes of every version since the last one, and what to download.
    $body = (Invoke-Changelog $checkout @('notes', $Version, $previous)) -join "`n"
    $lead = if ($Intro) { [IO.File]::ReadAllText($Intro).Replace("`r", '').Trim() } else {
        "**Windows x64** · Open **Settings → About → Check for Updates** to update. For a first install, download **$installerName** below.`n`n" +
        "### Download and verification`n`nThe Windows installer is unsigned. Compare its SHA-256 with **SHA256SUMS.txt** before running a manual download. " +
        "The installer includes the corresponding source code. [View the source](https://github.com/$repository/tree/v$Version)."
    }
    # After the comment that older apps read, or at the top of a candidate's page.
    $at = if ($body.StartsWith('<!--')) { $body.IndexOf('-->') + 3 } else { 0 }
    $text = ($body.Substring(0, $at) + "`n`n" + $lead + "`n`n" + $body.Substring($at).Trim()).Trim() + "`n"
    if ($text.Length -gt 125000) { throw 'The release page is longer than GitHub accepts.' }
    [IO.File]::WriteAllText($page, $text)
    [IO.File]::WriteAllText($sums, "$(Get-Sha $setup)  $installerName`n")

    # Build-Installer.ps1 has already looked for this computer's own paths and names in every file.
    # Here the release page is read too, and all of it again for the words of local/ship.json.
    $null = & (Join-Path $checkout 'packaging/windows/Test-LocalPayload.ps1') -Binary $exe -SourceArchive $sourceZip `
        -AdditionalFiles $helper, $setup, $page, $sums -PrivateWords @($settings.privateWords | Where-Object { $_ })
}

# A push makes public every commit since the last public one, and what a later commit removed.
function Confirm-History([string] $Public, [string] $Commit) {
    $checked = & (Join-Path $source 'packaging/windows/Test-LocalHistory.ps1') -Repository $source -Public $Public -Commit $Commit `
        -PrivateWords @($settings.privateWords | Where-Object { $_ })
    Say "history: $checked"
}

# ---------------------------------------------------------------- steps that run beside each other

function Start-Step($Step) {
    $Step.log = Join-Path $logs "$($Step.name).log"
    $Step.errors = Join-Path $logs "$($Step.name).err.log"
    Say "$($Step.name): started"
    $Step.watch = [Diagnostics.Stopwatch]::StartNew()
    $quoted = $Step.arguments | ForEach-Object { if ($_ -match '[\s"]') { '"' + $_ + '"' } else { $_ } }
    # What is started inherits it.
    $self = [Diagnostics.Process]::GetCurrentProcess()
    $usual = $self.PriorityClass
    try {
        if ($Step.priority) { $self.PriorityClass = $Step.priority }
        $Step.process = Start-Process -FilePath $Step.program -ArgumentList $quoted -WorkingDirectory $checkout -PassThru -NoNewWindow `
            -RedirectStandardOutput $Step.log -RedirectStandardError $Step.errors -Environment $Step.environment
    } finally { $self.PriorityClass = $usual }
    $null = $Step.process.Handle # keeps the exit code readable
}

# Ends a step and what it started. A compiler cache's server is shared by every build of the
# computer, so it and the compilers it runs are left alone.
function Stop-Step($Step) {
    $all = @(Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name, CreationDate)
    $queue = [Collections.Generic.Queue[object]]::new()
    $all | Where-Object ProcessId -EQ $Step.process.Id | ForEach-Object { $queue.Enqueue($_) }
    while ($queue.Count) {
        $one = $queue.Dequeue()
        # A child is never older than its parent; without this a reused process id could match.
        $all | Where-Object { $_.ParentProcessId -eq $one.ProcessId -and $_.Name -ne 'sccache.exe' -and $_.CreationDate -ge $one.CreationDate } |
            ForEach-Object { $queue.Enqueue($_) }
        Stop-Process -Id $one.ProcessId -Force -ErrorAction SilentlyContinue
    }
    $null = $Step.process.WaitForExit(10000)
}

function Show-Failure($Step) {
    foreach ($path in $Step.log, $Step.errors) {
        if ((Get-Item -LiteralPath $path).Length) {
            Write-Host "--- end of $path"
            Get-Content -LiteralPath $path -Tail 40 | Write-Host
        }
    }
}

# Runs the steps, each as soon as those it waits for have passed and its `when` holds, or nothing
# else is left running. The first failure stops all.
function Invoke-Steps([object[]] $Steps) {
    $passed = [Collections.Generic.HashSet[string]]::new()
    $running = [Collections.Generic.List[object]]::new()
    $waiting = [Collections.Generic.List[object]]::new()
    foreach ($step in $Steps) {
        if ($step.proven) { Say "$($step.name): already proven for this source"; $null = $passed.Add($step.name); $times[$step.name] = 'reused' }
        else { $waiting.Add($step) }
    }
    try {
        while ($waiting.Count + $running.Count) {
            foreach ($step in @($waiting)) {
                if (@($step.after | Where-Object { -not $passed.Contains($_) }).Count) { continue }
                if ($step.when -and $running.Count -and -not (& $step.when)) { continue }
                $null = $waiting.Remove($step)
                Start-Step $step
                $running.Add($step)
            }
            Start-Sleep -Milliseconds 150
            foreach ($step in @($running)) {
                if (-not $step.process.HasExited) { continue }
                $null = $running.Remove($step)
                $seconds = $step.watch.Elapsed.TotalSeconds
                if ($step.process.ExitCode -ne 0) {
                    Show-Failure $step
                    throw "$($step.name) failed (exit code $($step.process.ExitCode)) after $([math]::Round($seconds)) s."
                }
                Set-Proof $step.name (& $step.finish $step) $seconds
                $times[$step.name] = [math]::Round($seconds, 1)
                Say ('{0}: passed in {1:n1} s' -f $step.name, $seconds)
                $null = $passed.Add($step.name)
            }
        }
    } finally {
        foreach ($step in $running) { Say "$($step.name): stopped"; Stop-Step $step }
    }
}

# ---------------------------------------------------------------- 1. preflight

$order = Get-VersionOrder $Version
$settingsFile = if ($env:LOCAL_CHARTS_SHIP_SETTINGS) { $env:LOCAL_CHARTS_SHIP_SETTINGS } else { Join-Path $source 'local/ship.json' }
$settings = if (Test-Path -LiteralPath $settingsFile) { Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json } else { [pscustomobject]@{} }
$known = 'branch', 'work', 'compiler', 'unpacker', 'jq', 'publisher', 'jobs', 'privateWords'
foreach ($name in $settings.PSObject.Properties.Name) { if ($name -cnotin $known) { throw "Unknown setting '$name' in ship.json. Known: $($known -join ', ')." } }
foreach ($name in 'Branch', 'Work', 'Compiler', 'Unpacker', 'Jq', 'Publisher', 'Jobs') {
    if (-not $PSBoundParameters.ContainsKey($name) -and $settings.$name) { Set-Variable -Name $name -Value $settings.$name }
}
if (-not $Branch) { $Branch = 'main' }
if (-not $Work) { $Work = Join-Path $source 'target/ship' }
if (-not $Jobs) { $Jobs = 10 }
if ($Jobs -lt 1 -or $Jobs -gt 32) { throw 'Jobs is a number from 1 to 32.' }
if ($Publish -and $Version -match '-rc\.') { throw 'A candidate is not announced or offered to anyone: build it without -Publish.' }

Say "Local Charts $Version from $Branch"
$sh = Find-Tool '' 'sh.exe' @((Join-Path $env:ProgramFiles 'Git/bin/sh.exe'), (Join-Path $env:ProgramFiles 'Git/usr/bin/sh.exe'))
$jqPath = Find-Tool $Jq 'jq.exe'
$compilerPath = Find-Tool $Compiler 'ISCC.exe' @((Join-Path $env:LOCALAPPDATA 'Programs/Inno Setup 6/ISCC.exe'), (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6/ISCC.exe'))
$unpackerPath = Find-Tool $Unpacker 'innounp.exe'
$cargo = Find-Tool '' 'cargo.exe'
$pwsh = (Get-Process -Id $PID).Path
if ($Publisher) { $Publisher = Find-Tool $Publisher 'The publisher script' }
if ($Intro) { $Intro = (Resolve-Path -LiteralPath $Intro).Path }
if ($Publish) {
    $gh = Find-Tool '' 'gh.exe'
    if (-not $Publisher) { throw 'Name the publisher script in local/ship.json to publish.' }
    if (-not $settings.privateWords) { throw 'Name the words no public file or commit may hold (privateWords in local/ship.json) to publish.' }
}
if (-not $settings.privateWords) { Write-Warning 'local/ship.json names no privateWords: only the paths and names of this computer are looked for.' }

$current = Invoke-Git $source rev-parse --abbrev-ref HEAD
if ($current -cne $Branch) { throw "Releases are cut from '$Branch', and '$current' is checked out." }
$dirty = @(Invoke-Git $source status --porcelain --untracked-files=all)
if ($dirty.Count) { throw "The working tree has uncommitted changes:`n$($dirty -join "`n")" }

$Work = (New-Item -ItemType Directory -Force -Path $Work).FullName
$free = [IO.DriveInfo]::new([IO.Path]::GetPathRoot($Work)).AvailableFreeSpace / 1GB
if ($free -lt 20) { throw ('Only {0:n0} GB is free for {1}. A release needs 20 GB.' -f $free, $Work) }
$lock = try { [IO.File]::Open((Join-Path $Work 'ship.lock'), 'OpenOrCreate', 'ReadWrite', 'None') } catch { throw "Another release is running in $Work." }

try {
    $versionFile = Join-Path $source 'packaging/windows/VERSION'
    # The last known public main says which version is out, with or without its tag. When it is this
    # very commit, a publication is being finished.
    $public = git -C $source rev-parse -q --verify refs/remotes/origin/main
    if ($public -and $public -cne (Invoke-Git $source rev-parse HEAD) -and (git -C $source show "${public}:packaging/windows/VERSION") -ceq $Version) {
        throw "$Version is already on the public main. A published version is never built again: choose the next one."
    }
    # Now rather than when publishing: the history has to be written anew if this finds something.
    if ($public) { Confirm-History $public 'HEAD' } else { Write-Warning 'The public main is not known here, so the commits a release makes public are not looked through.' }
    $before = [IO.File]::ReadAllText($versionFile).Trim()
    $archive = Get-Content -LiteralPath (Join-Path $source 'release-notes.json') -Raw | ConvertFrom-Json
    # A tag on this very commit is a release whose announcement is still to be made.
    $tagged = git -C $source rev-parse -q --verify "refs/tags/v$Version^{commit}"
    if ($tagged -and $tagged -cne (Invoke-Git $source rev-parse HEAD)) { throw "v$Version is already tagged. A published version is never built again: choose the next one." }
    $null = Invoke-Changelog $source @('check')
    $fragments = @(Invoke-Changelog $source @('files') | Where-Object { $_ })
    $prepared = $before -ceq $Version
    if ($prepared) {
        # A run that got this far earlier.
        if ($archive.versions[0].version -cne $Version) { throw "packaging/windows/VERSION is $Version, but release-notes.json has no notes for it." }
        if ($fragments.Count) {
            throw "The notes of $Version are written, and changes/ holds new ones: $($fragments -join ', '). Revert the commit that set the version (git revert), then run this again."
        }
        $previous = $archive.versions[1].version
    } else {
        if ($order -le (Get-VersionOrder $before)) { throw "$Version is not newer than $before." }
        if ($archive.versions.version -ccontains $Version) { throw "release-notes.json already has an entry for $Version." }
        if (-not $fragments.Count) { throw 'changes/ holds no release notes. Write them first (changes/README.md).' }
        $previous = $before
    }
    $times.preflight = [math]::Round($clock.Elapsed.TotalSeconds, 1)
    Say 'preflight: passed'

    # ------------------------------------------------------------ 2. version and notes

    $start = $clock.Elapsed.TotalSeconds
    if ($prepared) {
        Say 'version and notes: already in this commit'
    } else {
        $files = 'packaging/windows/VERSION', 'CHANGELOG.md', 'release-notes.json'
        try {
            # The notes tool reads lines without carriage returns; git stores them that way.
            foreach ($name in 'CHANGELOG.md', 'release-notes.json') {
                $path = Join-Path $source $name
                [IO.File]::WriteAllText($path, [IO.File]::ReadAllText($path).Replace("`r", ''))
            }
            $null = Invoke-Changelog $source @('insert', $Version, (Get-Date -Format 'yyyy-MM-dd'))
            [IO.File]::WriteAllText($versionFile, "$Version`r`n")
            $null = Invoke-Git $source -c core.safecrlf=false add -- @files
            $null = Invoke-Git $source rm -q -- @fragments
            $subject = "Local Charts $Version" + $(if ($Title) { ": $Title" })
            $null = Invoke-Git $source commit -q -m $subject
        } catch {
            $null = git -C $source reset -q -- @files changes
            $null = git -C $source checkout -q -- @files changes
            throw
        }
        Say "version and notes: committed as '$subject'"
    }
    $times.notes = [math]::Round($clock.Elapsed.TotalSeconds - $start, 1)
    $commit = Invoke-Git $source rev-parse HEAD
    $tree = Invoke-Git $source rev-parse 'HEAD^{tree}'

    # ------------------------------------------------------------ the release checkout

    # Always the same folder: paths are part of what Cargo compares, so every release after the
    # first reuses the compiled dependencies. It also leaves the working tree free for other work.
    $start = $clock.Elapsed.TotalSeconds
    $checkout = Join-Path $Work 'checkout'
    if (-not (Test-Path -LiteralPath (Join-Path $checkout '.git'))) {
        git clone -q --local --no-checkout $source $checkout
        if ($LASTEXITCODE -ne 0) { throw 'The release checkout could not be created.' }
    }
    $null = Invoke-Git $checkout fetch -q --no-tags $source $commit
    # What the payload check looks for: the committer's address and the repository's name.
    foreach ($name in 'user.name', 'user.email', 'remote.origin.url') {
        $value = git -C $source config --get $name
        if ($value) { $null = Invoke-Git $checkout config $name $value }
    }
    $null = Invoke-Git $checkout checkout -q --force --detach $commit
    $null = Invoke-Git $checkout clean -q -f -d
    Confirm-Checkout
    # Build-Installer.ps1 leaves an unpacked copy of every installer it checks.
    Remove-Item -LiteralPath (Join-Path $checkout 'target/installer-verification') -Recurse -Force -ErrorAction SilentlyContinue
    $times.checkout = [math]::Round($clock.Elapsed.TotalSeconds - $start, 1)

    $cargoFolder = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $compilerFacts = @(
        rustc -Vv; & $cargo -V
        # This computer's own Cargo settings reach every build.
        'config.toml', 'config' | ForEach-Object { Join-Path $cargoFolder $_ } | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | ForEach-Object { Get-Sha $_ }
    ) -join "`n"
    $packers = @($compilerPath, (Join-Path (Split-Path $compilerPath) 'ISCmplr.dll'), $unpackerPath | Where-Object { Test-Path -LiteralPath $_ } | ForEach-Object { Get-Sha $_ }) -join ' '
    $keyText = "$tree`n$features`n$compilerFacts"
    $key = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($keyText))).ToLowerInvariant()
    $results = (New-Item -ItemType Directory -Force -Path (Join-Path $Work "releases/$Version-$($key.Substring(0, 12))")).FullName
    $proofs = (New-Item -ItemType Directory -Force -Path (Join-Path $results 'proofs')).FullName
    $logs = (New-Item -ItemType Directory -Force -Path (Join-Path $results 'logs')).FullName

    $exe = Join-Path $results 'Local Charts.exe'
    $helper = Join-Path $results 'Local Charts Alerts.exe'
    $setup = Join-Path $results $installerName
    $sourceZip = Join-Path $results 'Local-Charts-Source.zip'
    $page = Join-Path $results 'release-notes.md'
    $sums = Join-Path $results 'SHA256SUMS.txt'

    # ------------------------------------------------------------ 3 to 6. tests, build, checks, smoke

    # A test build is a development build, and no test may reach a real Gateway. Nothing the caller
    # set for this app, Cargo, the compilers or SQLite's build changes what is tested or built.
    $callers = '^(DEGENVIEW_|LOCAL_CHARTS_|SOURCE_DATE_EPOCH$|CARGO_(PROFILE|BUILD|TARGET|UNSTABLE)_|CARGO_(INCREMENTAL|TARGET_DIR|ENCODED_\w+)$|RUSTC|RUST(DOC)?FLAGS$|RUST_TEST_|(HOST_|TARGET_)?(CC|CXX|AR|CFLAGS|CXXFLAGS|ARFLAGS)(_|$)|_?CL_?$|_?LINK_?$|(LIB)?SQLITE3?_)'
    $clean = @{}
    foreach ($name in (Get-ChildItem Env:).Name) { if ($name -match $callers) { $clean[$name] = $null } }
    $testing = $clean.Clone()
    $testing.DEGENVIEW_BUILD_ID = 'development'
    $testResult = Join-Path $checkout "target/fast/passed-$commit.json"
    $payload = Join-Path $checkout 'target/share-payload'
    $built = Join-Path $payload 'Local Charts.exe'
    $builtHelper = Join-Path $payload 'Local Charts Alerts.exe'
    $builtSetup = Join-Path $checkout "target/installer-output/$installerName"

    $buildProof = Get-Proof 'build'
    if ($buildProof -and (-not $buildProof.files.'Local Charts Alerts.exe' -or -not (Confirm-Files $buildProof))) { $buildProof = $null }
    $packageProof = if ($buildProof) { Get-Proof 'installer' }
    if ($packageProof -and ($packageProof.application -cne $buildProof.files.'Local Charts.exe' -or $packageProof.helper -cne $buildProof.files.'Local Charts Alerts.exe' -or $packageProof.packers -cne $packers -or -not (Confirm-Files $packageProof))) { $packageProof = $null }
    $smokeProof = if ($buildProof) { Get-Proof 'smoke' }
    if ($smokeProof -and $smokeProof.application -cne $buildProof.files.'Local Charts.exe') { $smokeProof = $null }

    # The two builds share the computer when there is memory for both. The release build peaks at
    # about 7 GB and the test build at about 17 GB; 12 GB stay free for everything else.
    $freeMemory = (Get-CimInstance Win32_OperatingSystem).FreePhysicalMemory / 1MB
    $together = $freeMemory -ge 36
    if (-not $together) { Say ('{0:n0} GB of memory is free: the release build starts once the tests are compiled' -f $freeMemory) }
    $testsCompiled = {
        if ($together) { return $true }
        return [bool](Get-ChildItem -LiteralPath $logs -Filter 'tests*.log' | Select-String -Pattern 'Finished `test` profile' -List)
    }

    Remove-Item -Path (Join-Path $logs 'tests*.log') -ErrorAction SilentlyContinue
    Invoke-Steps @(
        @{
            name = 'tests'; after = @(); proven = [bool](Get-Proof 'tests'); environment = $testing
            program = $pwsh; arguments = @('-NoProfile', '-File', (Join-Path $checkout 'tools/fast.ps1'), 'full', '-Jobs', "$Jobs")
            finish = {
                Confirm-Checkout
                # An exit code of 0 is not enough: the pass must be written down, for this commit.
                $result = if (Test-Path -LiteralPath $testResult) { Get-Content -LiteralPath $testResult -Raw | ConvertFrom-Json }
                if ($result.commit -cne $commit -or -not ($result.passed -gt 0)) { throw 'The test step ended without a recorded pass for this commit.' }
                Say "tests: $($result.summary)"
                return @{ command = 'fast.ps1 full'; passed_count = $result.passed; ignored_count = $result.ignored; programs = $result.programs }
            }
        },
        @{
            # Behind the tests, which run below normal: many of them wait for each other with a limit.
            name = 'build'; priority = 'Idle'; after = @(); when = $testsCompiled; proven = [bool]$buildProof; environment = $clean
            program = $pwsh; arguments = @('-NoProfile', '-File', (Join-Path $checkout 'Build-LocalCharts.ps1'), '-Share', '-Jobs', "$Jobs")
            finish = {
                Confirm-Checkout
                Copy-Item -LiteralPath $built -Destination $exe -Force
                Copy-Item -LiteralPath $builtHelper -Destination $helper -Force
                return @{ files = @{ 'Local Charts.exe' = Get-Sha $built; 'Local Charts Alerts.exe' = Get-Sha $builtHelper } }
            }
        },
        @{
            name = 'smoke'; after = @('build'); proven = [bool]$smokeProof; environment = $clean
            program = $pwsh; arguments = @('-NoProfile', '-File', (Join-Path $checkout 'tools/ship-smoke.ps1'), '-Exe', (Join-Path $results 'Local Charts.exe'), '-Version', $Version, '-Work', (Join-Path $Work 'smoke'), '-Result', (Join-Path $results 'smoke.json'))
            finish = {
                $seen = Get-Content -LiteralPath (Join-Path $results 'smoke.json') -Raw | ConvertFrom-Json
                if ($seen.sha256 -cne (Get-Proof 'build').files.'Local Charts.exe') { throw 'The smoke test ran another program than the one built.' }
                return @{ application = $seen.sha256; first_frame_seconds = $seen.first_frame_seconds }
            }
        },
        @{
            # Build-Installer.ps1 finds the program already built, packs it with the matching source,
            # unpacks the installer again and compares every file.
            name = 'installer'; after = @('build'); proven = [bool]$packageProof; environment = $clean
            program = $pwsh; arguments = @('-NoProfile', '-File', (Join-Path $checkout 'Build-Installer.ps1'), '-StageOnly', '-Jobs', "$Jobs", '-Compiler', $compilerPath, '-Unpacker', $unpackerPath)
            finish = {
                Confirm-Checkout
                $application = Get-Sha $built
                $agentHash = Get-Sha $builtHelper
                if ($agentHash -cne (Get-Proof 'build').files.'Local Charts Alerts.exe') { throw 'The alert helper in the installer differs from the build.' }
                if ($application -cne (Get-Proof 'build').files.'Local Charts.exe') { throw 'The installer holds another program than the one built.' }
                Copy-Item -LiteralPath $builtSetup -Destination (Join-Path $results $installerName) -Force
                Copy-Item -LiteralPath (Join-Path $payload 'Local-Charts-Source.zip') -Destination $results -Force
                # Now rather than after the tests: a wrong word stops the run minutes earlier.
                Confirm-Results
                return @{ application = $application; helper = $agentHash; packers = $packers; files = @{ $installerName = Get-Sha $builtSetup; 'Local-Charts-Source.zip' = Get-Sha (Join-Path $payload 'Local-Charts-Source.zip') } }
            }
        }
    )

    # The files a run reuses are checked like new ones.
    $start = $clock.Elapsed.TotalSeconds
    $buildProof, $packageProof, $smokeProof, $testProof = 'build', 'installer', 'smoke', 'tests' | ForEach-Object { Get-Proof $_ }
    if (-not ($buildProof -and $packageProof -and $smokeProof -and $testProof)) { throw 'A step has no proof.' }
    if (-not (Confirm-Files $buildProof) -or -not (Confirm-Files $packageProof)) { throw 'A result is missing. Run this again.' }
    Confirm-Results
    $times.checks = [math]::Round($clock.Elapsed.TotalSeconds - $start, 1)
    Say 'checks: passed'

    [ordered]@{
        version = $Version; commit = $commit; tree = $tree; previous = $previous; sha256 = $packageProof.files.$installerName
        installer_bytes = (Get-Item -LiteralPath $setup).Length; application = $buildProof.files.'Local Charts.exe'
        helper = $buildProof.files.'Local Charts Alerts.exe'; helper_bytes = (Get-Item -LiteralPath $helper).Length
        application_bytes = (Get-Item -LiteralPath $exe).Length; archive = $packageProof.files.'Local-Charts-Source.zip'
        tests = $testProof.command; tests_passed = $testProof.passed_count; tests_ignored = $testProof.ignored_count; seconds = $times; total_seconds = [math]::Round($clock.Elapsed.TotalSeconds, 1)
    } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $results 'release.json')
    # Each release keeps about 240 MB. The newest five stay.
    Get-ChildItem -LiteralPath (Split-Path $results) -Directory | Sort-Object LastWriteTime -Descending | Select-Object -Skip 5 |
        Where-Object FullName -NE $results | Remove-Item -Recurse -Force

    Write-Host ''
    Write-Host "Local Charts $Version is ready"
    Write-Host "  installer  $setup"
    $sum = $packageProof.files.$installerName
    Write-Host "  SHA-256    $sum"
    Write-Host "  commit     $commit on $Branch"
    Write-Host "  tests      $($testProof.passed_count) passed, $($testProof.ignored_count) ignored"
    Write-Host "  notes      $page"
    Write-Host ('  seconds    ' + (($times.GetEnumerator() | ForEach-Object { "$($_.Key) $($_.Value)" }) -join ', '))
    Write-Host ''

    # ------------------------------------------------------------ 7. publishing

    if (-not $Publish) {
        Write-Host 'Nothing was published. With -Publish this would:'
        $new = if ($public) { @(Invoke-Git $source rev-list "$public..$commit").Count } else { 'unknown number of' }
        Write-Host "  1. push $($commit.Substring(0, 9)) to main of github.com/$repository (fast-forward only, $new new commits)"
        Write-Host "  2. draft the release v$Version with $installerName, SHA256SUMS.txt and the notes above"
        Write-Host '  3. compare the SHA-256 GitHub reports for both files, then make the release public'
        Write-Host "  4. run the publisher's check of the public release, then announce it to running apps"
        if (-not $Publisher) { Write-Host '     (no publisher is set in local/ship.json)' }
        return
    }

    $start = $clock.Elapsed.TotalSeconds
    $remote = git -C $source config --get remote.origin.url
    if ($remote -notmatch "github\.com[/:]$([regex]::Escape($repository))(\.git)?/?$") { throw "origin is not github.com/$repository." }
    $null = Invoke-Git $source fetch -q --no-tags origin main
    git -C $source merge-base --is-ancestor FETCH_HEAD $commit
    if ($LASTEXITCODE -ne 0) { throw 'The public main has commits this release lacks. Bring them in first.' }
    Confirm-History 'FETCH_HEAD' $commit
    function Get-Release {
        $answer = & $gh release view "v$Version" --repo $repository --json 'isDraft,isPrerelease,targetCommitish,assets' 2>&1
        if ($LASTEXITCODE -eq 0) { return $answer | ConvertFrom-Json }
        if ("$answer" -match 'release not found') { return $null }
        throw "GitHub did not answer: $answer"
    }
    $release = Get-Release
    if (-not $release) {
        $null = Invoke-Git $source push -q origin "${commit}:refs/heads/main"
        Say 'publish: source pushed'
        & $gh release create "v$Version" $setup $sums --repo $repository --draft --target $commit --title "Local Charts $Version" --notes-file $page | Out-Null
        if ($LASTEXITCODE -ne 0) { throw 'The draft release was not created.' }
        $release = Get-Release
    }
    if ($release.targetCommitish -cne $commit -and $release.isDraft) { throw "The draft v$Version is for another commit. Delete it on GitHub first." }
    if (@($release.assets).Count -ne 2) { throw "v$Version holds $(@($release.assets).Count) files instead of 2." }
    foreach ($path in $setup, $sums) {
        $name = Split-Path $path -Leaf
        $asset = @($release.assets | Where-Object name -CEQ $name)
        if ($asset.Count -ne 1 -or $asset[0].digest -cne "sha256:$(Get-Sha $path)") { throw "GitHub's $name is not the file that was checked. The release stays as it is." }
    }
    if ($release.isDraft) {
        & $gh release edit "v$Version" --repo $repository --draft=false --latest | Out-Null
        if ($LASTEXITCODE -ne 0) { throw 'The draft was not made public.' }
        Say 'publish: release is public'
    }
    # GitHub can take a moment to name a new release the latest one.
    foreach ($try in 1..6) {
        & $pwsh -NoProfile -File $Publisher -Version $Version -Sha256 $sum -CheckOnly
        if ($LASTEXITCODE -eq 0) { break }
        if ($try -eq 6) { throw "The publisher's check failed. The release is public and was not announced; run this again to retry." }
        Start-Sleep -Seconds 10
    }
    & $pwsh -NoProfile -File $Publisher -Version $Version -Sha256 $sum
    if ($LASTEXITCODE -ne 0) { throw 'The release is public, but its announcement failed; run this again to retry.' }
    Say ('publish: done in {0:n1} s' -f ($clock.Elapsed.TotalSeconds - $start))
} finally {
    $lock.Dispose()
}
