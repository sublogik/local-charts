# Fast rebuilds and tests on Windows. See "Running tests" in AGENTS.md.
#   tools/fast.ps1 check   compiles the app and its crates without tests
#   tools/fast.ps1 quick   tests what your uncommitted edits can affect, the nearest tests first
#   tools/fast.ps1 full    runs every test of every workspace package and proves that it did
# Only `full` on a commit counts before a release: exit code 0 with nothing uncommitted, 2 when all
# passed but something is uncommitted, 1 otherwise.
[CmdletBinding()]
param(
    [Parameter(Mandatory, Position = 0)] [ValidateSet('check', 'quick', 'full')] [string] $Mode,
    # quick: count everything changed after this commit, not only what is uncommitted.
    [string] $Since = 'HEAD',
    # quick: stop after the nearest tests.
    [switch] $Near,
    # full: run again although this commit has passed.
    [switch] $Again,
    [ValidateRange(1, 64)] [int] $Jobs = 10,
    # Tests at once. Most of the slow ones wait for a socket or a timer, so more than the cores in use.
    [ValidateRange(1, 256)] [int] $Threads = 32,
    # Old incremental caches go once the build folder is bigger than this.
    [int] $MaxGB = 25
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$features = 'share-desktop'
# The tests that share this name's part run in a process of their own beside the rest of their binary:
# they mostly wait, and one process with everything spends a quarter of its time on its own locks.
$apart = @{ 'local-charts' = @('service::', 'layout_tests::') }
$clock = [Diagnostics.Stopwatch]::StartNew()

function Invoke-Git { $out = & git -C $root @args; if ($LASTEXITCODE) { throw "git $args failed" }; $out }

function Get-Workspace {
    $text = & cargo metadata --format-version 1 --no-deps --locked
    if ($LASTEXITCODE) { throw 'cargo metadata failed' }
    $text | ConvertFrom-Json
}

# Builds the tests cargo's arguments select and returns each test program once. `$rebuilt` holds what
# cargo had to build for it.
function Build-Tests([string[]] $Select) {
    $script:rebuilt = @()
    $found = & cargo test --no-run --locked --jobs $Jobs --message-format json-render-diagnostics @Select | ForEach-Object {
        if ($_.StartsWith('{') -and $_.Contains('"fresh":false')) { $script:rebuilt += ($_ | ConvertFrom-Json).target.name }
        if ($_.StartsWith('{') -and $_.Contains('"executable":"')) { $_ | ConvertFrom-Json }
    }
    if ($LASTEXITCODE) { throw 'The build failed.' }
    foreach ($unit in $found | Where-Object { $_.profile.test }) {
        $package = $workspace.packages | Where-Object { $_.id -eq $unit.package_id }
        [pscustomobject]@{
            Package = $package.name; Version = $package.version; Folder = Split-Path -Parent $package.manifest_path
            Target = $unit.target.name; Kind = $unit.target.kind[0]; Exe = $unit.executable
        }
    }
}

# What git says is changed here, whatever the user's own settings hide.
function Get-Changes { Invoke-Git status --porcelain --untracked-files=all --ignore-submodules=none }

# Path, size and times of every tracked file. Tests read many of them while they run.
function Get-FileState {
    $state = [Text.StringBuilder]::new()
    foreach ($file in Invoke-Git -c core.quotePath=false ls-files) {
        $info = [IO.FileInfo]::new((Join-Path $root $file))
        $null = $state.Append("$file|$($info.Exists)|").Append($info.LastWriteTimeUtc.Ticks).Append('|').Append($info.CreationTimeUtc.Ticks).Append('|')
        if ($info.Exists) { $null = $state.Append($info.Length) }
        $null = $state.Append("`n")
    }
    "$state"
}

# The tests `Program` holds, name to whether it is ignored.
function Get-Listed($Program) {
    # A hashtable ignores case, Rust does not.
    $listed = [Collections.Generic.Dictionary[string, bool]]::new([StringComparer]::Ordinal)
    foreach ($ignored in $false, $true) {
        [string[]] $more = if ($ignored) { '--ignored' } else { @() }
        $lines = & $Program.Exe --list --format terse @more
        if ($LASTEXITCODE) { throw "$($Program.Exe) lists no tests" }
        foreach ($line in $lines) { if ($line -cmatch '^(.+): test$') { $listed[$Matches[1]] = $ignored } }
    }
    $listed
}

function Start-Tests($Program, [string[]] $Arguments, [int] $AtOnce) {
    $script:run++
    $log = Join-Path $logs "$run-$($Program.Target)"
    # What cargo gives a test. Only here: cargo builds `ring` and all that uses it again when it finds
    # these in its own environment.
    $own = @{ CARGO_MANIFEST_DIR = $Program.Folder; CARGO_PKG_NAME = $Program.Package; CARGO_PKG_VERSION = $Program.Version }
    $process = Start-Process -FilePath $Program.Exe -WorkingDirectory $Program.Folder -NoNewWindow -PassThru -Environment $own `
        -ArgumentList (@($Arguments) + "--test-threads=$AtOnce" | Where-Object { $_ }) `
        -RedirectStandardOutput "$log.log" -RedirectStandardError "$log.err"
    # Without a handle of its own the exit code is lost once the process is gone.
    $null = $process.Handle
    [pscustomobject]@{ Program = $Program; Process = $process; Log = "$log.log"; Err = "$log.err" }
}

# Waits for `Runs` and adds what each test said to `$said`; returns the runs that did not end well.
function Complete-Tests($Runs) {
    foreach ($one in $Runs) {
        $one.Process.WaitForExit()
        $ended = $false
        foreach ($line in [IO.File]::ReadLines($one.Log)) {
            if ($line -cmatch '^test (.+?)(?: - should panic)? \.\.\. (ok|FAILED|ignored)\b') {
                $key = "$($one.Program.Exe)|$($Matches[1])"
                if ($said.ContainsKey($key)) { throw "$key ran twice" }
                $said[$key] = $Matches[2]
            }
            elseif ($line -cmatch '^test result: ok\. ') { $ended = $true }
        }
        if ($one.Process.ExitCode -or -not $ended) { $one }
    }
}

function Show-Failures($Runs) {
    foreach ($one in $Runs) {
        Write-Host "`n$($one.Program.Package) ($($one.Program.Target)) failed, exit code $($one.Process.ExitCode):" -ForegroundColor Red
        $text = [IO.File]::ReadAllText($one.Log)
        $at = $text.IndexOf("`nfailures:")
        if ($at -lt 0) { $at = [Math]::Max(0, $text.Length - 3000) }
        Write-Host $text.Substring($at, [Math]::Min(12000, $text.Length - $at))
        Get-Content $one.Err -Tail 15 | Write-Host
    }
}

# Runs all of `Programs` but the tests `Done` selects: the ones with parts and their parts side by side,
# and the small ones in turn beside them.
function Invoke-Everything($Programs, [hashtable] $Done = @{}) {
    $big = @($Programs | Where-Object { $_.Kind -eq 'lib' -and $apart[$_.Package] })
    $runs = @(foreach ($program in $big) {
        $skip = @($Done[$program.Exe] | Where-Object { $_ } | ForEach-Object { '--skip'; $_ })
        $names = $apart[$program.Package]
        Start-Tests $program ($names + $skip) ([Math]::Max(1, [int]($Threads * 0.75)))
        Start-Tests $program (@($names | ForEach-Object { '--skip'; $_ }) + $skip) ([Math]::Max(1, [int]($Threads / 2)))
    })
    foreach ($program in $Programs | Where-Object { $big -notcontains $_ }) {
        Complete-Tests (Start-Tests $program @() ([Math]::Max(1, [int]($Threads / 3))))
    }
    Complete-Tests $runs
}

# Every listed test must have run and passed, but for those marked `#[ignore]`.
function Get-Counts($Programs) {
    $passed = 0; $ignored = 0; $wrong = @()
    foreach ($program in $Programs) {
        $listed = Get-Listed $program
        foreach ($name in $listed.Keys) {
            $result = $said["$($program.Exe)|$name"]
            if ($result -ceq 'ok' -and -not $listed[$name]) { $passed++ }
            elseif ($result -ceq 'ignored' -and $listed[$name]) { $ignored++ }
            else { $wrong += "$($program.Package) $name`: $(if ($result) { $result } else { 'did not run' })" }
        }
    }
    if ($said.Count -ne $passed + $ignored + @($wrong | Where-Object { $_ -notmatch 'did not run$' }).Count) {
        $wrong += 'tests ran that no program lists'
    }
    [pscustomobject]@{ Passed = $passed; Ignored = $ignored; Wrong = $wrong }
}

# Rustdoc runs examples itself, so --no-run produces no executable to inventory.
function Get-DocCounts {
    $expected = @($workspace.packages.targets | Where-Object { $_.doctest }).Count
    $passed = 0; $ignored = 0; $reports = 0
    if ($expected) {
        & cargo test --doc --workspace --locked --jobs $Jobs --features $features -- --format pretty |
            Tee-Object -FilePath (Join-Path $logs 'doctests.log') | ForEach-Object {
                if ($_ -cmatch '^test result: ok\. (\d+) passed; 0 failed; (\d+) ignored; 0 measured; 0 filtered out;') {
                    $passed += [int]$Matches[1]
                    $ignored += [int]$Matches[2]
                    $reports++
                }
                Write-Host $_
            }
        if ($LASTEXITCODE -or $reports -lt $expected) { throw 'Documentation tests failed or did not report all results.' }
    }
    [pscustomobject]@{ Passed = $passed; Ignored = $ignored }
}

# Incremental caches of other settings and old names pile up; the oldest go first.
function Limit-Cache {
    $folder = $workspace.build_directory
    if (-not $folder) { $folder = $workspace.target_directory }
    $files = @([IO.Directory]::EnumerateFiles($folder, '*', 'AllDirectories') | ForEach-Object { [IO.FileInfo] $_ })
    $size = ($files | Measure-Object Length -Sum).Sum / 1GB
    foreach ($old in Get-ChildItem (Join-Path $folder 'debug/incremental') -Directory -ErrorAction SilentlyContinue |
            Where-Object { $_.LastWriteTime -lt (Get-Date).AddHours(-12) } | Sort-Object LastWriteTime) {
        if ($size -le $MaxGB) { break }
        $size -= (Get-ChildItem $old.FullName -Recurse -File | Measure-Object Length -Sum).Sum / 1GB
        Remove-Item $old.FullName -Recurse -Force
    }
    if ($size -gt $MaxGB) { Write-Warning ('The build folder holds {0:n0} GB; `cargo clean` empties it.' -f $size) }
}

$kept = @{}
foreach ($key in 'DEGENVIEW_BUILD_ID', 'LOCAL_CHARTS_TEST_REAL_GATEWAY') {
    $kept[$key] = [Environment]::GetEnvironmentVariable($key)
}
$self = [Diagnostics.Process]::GetCurrentProcess()
$priority = $self.PriorityClass
Push-Location -LiteralPath $root
try {
    # Whatever else runs on this computer goes first. What is started here inherits it.
    $self.PriorityClass = 'BelowNormal'
    # One id for every development build, so that a commit alone rebuilds nothing.
    $env:DEGENVIEW_BUILD_ID = 'development'
    Remove-Item Env:LOCAL_CHARTS_TEST_REAL_GATEWAY -ErrorAction SilentlyContinue
    if ($Mode -eq 'check') {
        & cargo check --workspace --locked --jobs $Jobs --features $features
        if ($LASTEXITCODE) { exit 1 }
        'Compiled in {0:n0} s. No test ran.' -f $clock.Elapsed.TotalSeconds
        exit 0
    }
    $workspace = Get-Workspace
    $said = [Collections.Generic.Dictionary[string, string]]::new([StringComparer]::Ordinal)
    $run = 0
    $logs = Join-Path $root "target/fast/$Mode"
    $empty = {
        if (Test-Path $logs) { Remove-Item $logs -Recurse -Force }
        $null = New-Item -ItemType Directory -Force $logs
    }

    if ($Mode -eq 'full') {
        $commit = Invoke-Git rev-parse HEAD
        $dirty = @(Get-Changes).Count -gt 0
        # A pass is worth the same for the same commit, compiler and platform.
        $compiler = (& rustc -vV) -join '|'
        $proof = Join-Path $root "target/fast/passed-$commit.json"
        if (-not $dirty -and -not $Again -and (Test-Path $proof)) {
            $before = Get-Content $proof -Raw | ConvertFrom-Json
            if ($before.compiler -eq $compiler) { $before.summary + ' (run before; -Again repeats it)'; exit 0 }
        }
        . $empty
        $files = Get-FileState
        $programs = @(Build-Tests @('--workspace', '--features', $features))
        $built = $clock.Elapsed.TotalSeconds
        # Cargo must have built a program for every target that has tests switched on.
        foreach ($package in $workspace.packages) {
            foreach ($target in $package.targets | Where-Object { $_.test }) {
                if (-not ($programs | Where-Object { $_.Package -eq $package.name -and $_.Target -eq $target.name -and $_.Kind -eq $target.kind[0] })) {
                    throw "No test program for $($package.name) $($target.kind[0]) $($target.name)."
                }
            }
        }
        $docs = Get-DocCounts
        $failed = @(Invoke-Everything $programs)
        $counts = Get-Counts $programs
        $counts.Passed += $docs.Passed
        $counts.Ignored += $docs.Ignored
        Show-Failures $failed
        $counts.Wrong | Select-Object -First 40 | ForEach-Object { Write-Host $_ -ForegroundColor Red }
        $seconds = $clock.Elapsed.TotalSeconds
        if ($failed -or $counts.Wrong) { "FAILED: $($counts.Wrong.Count) of $($said.Count) tests, on commit $($commit.Substring(0, 9))."; exit 1 }
        # The programs must be the ones these files make: an edit undone before the end, or another
        # build into the same folder, shows in the files' times or in what cargo now builds again.
        $rebuilt = @()
        $differ = { Compare-Object @($programs.Exe) @((Build-Tests @('--workspace', '--features', $features)).Exe) }
        $changed = if ($commit -ne (Invoke-Git rev-parse HEAD)) { 'the commit' }
            elseif ($files -cne (Get-FileState) -or $dirty -ne (@(Get-Changes).Count -gt 0)) { 'the files' }
            elseif ((& $differ) -or $rebuilt) { 'the programs' }
        if ($changed) { "NO PROOF: $changed changed meanwhile. $(@($rebuilt | Select-Object -First 5) -join ' ')".Trim(); exit 1 }
        $summary = '{0} tests of {1} packages passed, {2} ignored, on commit {3}: build {4:n0} s, tests {5:n0} s.' -f `
            $counts.Passed, @($workspace.packages).Count, $counts.Ignored, $commit.Substring(0, 9), $built, ($seconds - $built)
        if ($dirty) { "$summary NO PROOF for a release: there are uncommitted changes."; exit 2 }
        # Written aside and moved, so that a crash cannot leave half a proof.
        [pscustomobject]@{ commit = $commit; compiler = $compiler; passed = $counts.Passed; ignored = $counts.Ignored; programs = $programs.Count; summary = $summary } |
            ConvertTo-Json | Set-Content "$proof.tmp" -Encoding utf8
        Move-Item "$proof.tmp" $proof -Force
        $summary
        try { Limit-Cache } catch { Write-Warning "Old caches stay: $_" }
        exit 0
    }

    # quick
    . $empty
    $changed = @(Invoke-Git diff --name-only --no-renames $Since) + @(Invoke-Git ls-files --others --exclude-standard) |
        Where-Object { $_ } | Sort-Object -Unique
    if (-not $changed) { "Nothing changed since $Since."; exit 0 }
    $folders = @{}
    foreach ($package in $workspace.packages) {
        $folders[$package.name] = (Split-Path -Parent $package.manifest_path).Replace('\', '/').Substring($root.Length).Trim('/')
    }
    $main = $folders.Keys | Where-Object { $folders[$_] -eq '' }
    $touched = @{}; $unsure = @()
    foreach ($file in $changed) {
        $owner = $folders.Keys | Where-Object { $folders[$_] -and $file.StartsWith($folders[$_] + '/') } | Select-Object -First 1
        if (-not $owner) { $owner = $main }
        $inside = if ($folders[$owner]) { $file.Substring($folders[$owner].Length + 1) } else { $file }
        # A manifest, an asset, a build script or a document can be read by any test.
        if ($inside -notmatch '^(src|tests)/.+\.rs$' -or $inside -match '^src/bin/') { $unsure += $file; continue }
        $names = @($inside -replace '^src/', '' -replace '\.rs$', '' -split '/')
        # The nearest: the file's own tests and those of the folder it is in. Only their order depends on
        # this; the others of the package follow. (Which modules name which says nothing here: from nearly
        # every file of the app, 96 of 100 tests can be reached.)
        $folder = @($names | Select-Object -SkipLast 1)
        $near1 = if ($inside -match '^tests/' -or "$names" -in 'lib', 'main') { @() }
            elseif ($names[-1] -in 'mod', 'tests' -or $names[-1] -like '*_tests') { @('tests', $names[-1]) | ForEach-Object { "$(($folder + $_) -join '::')::" } }
            else { "$($names -join '::')::", "$(($folder + 'tests') -join '::')::" }
        $touched[$owner] = @($touched[$owner]) + $near1
    }
    $wanted = @{}
    foreach ($name in $touched.Keys) { $wanted[$name] = $true }
    if ($unsure) {
        Write-Host "Everything, because of $($unsure[0])$(if ($unsure.Count -gt 1) { " and $($unsure.Count - 1) more" })."
        foreach ($name in $folders.Keys) { $wanted[$name] = $true }
    }
    do {
        $more = @($workspace.packages | Where-Object { -not $wanted[$_.name] -and ($_.dependencies | Where-Object { $_.path -and $wanted[$_.name] }) })
        foreach ($package in $more) { $wanted[$package.name] = $true }
    } while ($more)

    $answered = @()
    # The crates that were edited themselves build in seconds, and most mistakes show there.
    $small = @($touched.Keys | Where-Object { $_ -ne $main })
    if ($small) {
        $programs = @(Build-Tests @($small | ForEach-Object { '-p'; $_ }))
        $failed = @(Invoke-Everything $programs)
        $counts = Get-Counts $programs
        if ($failed -or $counts.Wrong) { Show-Failures $failed; $counts.Wrong | Select-Object -First 20; 'FAILED.'; exit 1 }
        '{0} tests of {1} passed after {2:n0} s.' -f $counts.Passed, ($small -join ', '), $clock.Elapsed.TotalSeconds
        $said.Clear(); $answered = $small
    }
    $rest = @($wanted.Keys | Where-Object { $answered -notcontains $_ })
    if (-not $rest -or ($Near -and -not $touched[$main])) {
        if (-not $answered) { 'No test is near the changes: none ran.' }
        'Not a proof for a release: that is `full`.'; exit 0
    }
    # The selection of `full`, so that nothing is built twice for other features.
    $programs = @(Build-Tests @('--workspace', '--features', $features) | Where-Object { $rest -contains $_.Package })
    $done = @{}
    $near1 = @($touched[$main] | Where-Object { $_ } | Sort-Object -Unique)
    if ($near1) {
        $program = $programs | Where-Object { $_.Package -eq $main -and $_.Kind -eq 'lib' }
        $failed = @(Complete-Tests (Start-Tests $program $near1 $Threads))
        if ($failed) { Show-Failures $failed; 'FAILED in the nearest tests.'; exit 1 }
        $count = @($said.Values | Where-Object { $_ -eq 'ok' }).Count
        if ($count) { 'The {0} nearest tests ({1}) passed after {2:n0} s.' -f $count, ($near1 -join ' '), $clock.Elapsed.TotalSeconds }
        else { "No test is near ($($near1 -join ' ')): none ran yet." }
        if ($Near) { 'Not a proof for a release: that is `full`.'; exit 0 }
        $done[$program.Exe] = $near1
    }
    $failed = @(Invoke-Everything $programs $done)
    $counts = Get-Counts $programs
    if ($failed -or $counts.Wrong) { Show-Failures $failed; $counts.Wrong | Select-Object -First 20; 'FAILED.'; exit 1 }
    '{0} tests the change can affect passed after {1:n0} s. Not a proof for a release: that is `full`.' -f $counts.Passed, $clock.Elapsed.TotalSeconds
}
finally {
    foreach ($key in $kept.Keys) { [Environment]::SetEnvironmentVariable($key, $kept[$key]) }
    $self.PriorityClass = $priority
    Pop-Location
}
