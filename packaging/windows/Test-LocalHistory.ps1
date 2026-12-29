# Looks for private text in what a push would make public: every commit message, file name and version
# of a file between two commits, those a later commit removed again included.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Repository,
    [Parameter(Mandatory)] [string] $Public,    # already public, with all before it
    [Parameter(Mandatory)] [string] $Commit,    # what would be pushed
    [string[]] $PrivateWords = @()
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'PrivateText.ps1')
$Repository = (Resolve-Path -LiteralPath $Repository).Path
function Read-Git { $answer = @(git -C $Repository @args); if ($LASTEXITCODE) { throw "git $($args[0]) failed." }; return $answer }

$range = "$Public..$Commit"
$commits = @(Read-Git rev-list $range)
if (-not $commits) { Write-Output 'No new commit.'; return }
$reader = [LocalCharts.PayloadReader]::new([string[]](Get-PrivateMarkers $Repository $PrivateWords))
$utf8 = [Text.Encoding]::UTF8

# A name or address the public history does not show yet is news to everyone.
$known = [Collections.Generic.HashSet[string]]::new([string[]]@(Read-Git log '--format=%an <%ae>%n%cn <%ce>' $Public))
foreach ($one in $commits) {
    foreach ($who in Read-Git show -s '--format=%an <%ae>%n%cn <%ce>' $one) {
        if (-not $known.Contains($who)) { throw "Commit $($one.Substring(0, 9)) has an author or committer that the public history does not name." }
    }
    $message = (Read-Git show -s '--format=%B' $one) -join "`n"
    if ($reader.Matches([IO.MemoryStream]::new($utf8.GetBytes($message)))) { throw "Private text in the message of commit $($one.Substring(0, 9))." }
}

# The files and folders those commits add. The commits themselves, which name their author, are done.
$new = [Collections.Generic.HashSet[string]]::new([string[]]$commits)
$paths = [Collections.Generic.Dictionary[string, string]]::new()
foreach ($line in Read-Git -c core.quotePath=false rev-list --objects $range) {
    $id, $path = $line -split ' ', 2
    if (-not $new.Contains($id)) { $paths[$id] = $path }
}
$scratch = [IO.Path]::GetTempFileName()
try {
    [IO.File]::WriteAllLines($scratch, [string[]]$paths.Keys)
    $git = Start-Process git -ArgumentList 'cat-file', '--batch' -WorkingDirectory $Repository -NoNewWindow -PassThru -Wait `
        -RedirectStandardInput $scratch -RedirectStandardOutput "$scratch.objects"
    if ($git.ExitCode) { throw 'git cat-file failed.' }
    $stream = [IO.File]::OpenRead("$scratch.objects")
    try {
        $count = 0
        while ($stream.Position -lt $stream.Length) {
            $header = [Text.StringBuilder]::new()
            while (($byte = $stream.ReadByte()) -ne 10) {
                if ($byte -lt 0) { throw 'git cat-file ended early.' }
                $null = $header.Append([char]$byte)
            }
            $id, $kind, $size = "$header" -split ' '
            if ($kind -notin 'blob', 'tree', 'tag') { throw "git cat-file answered '$header'." }
            $bytes = [byte[]]::new([int]$size)
            $stream.ReadExactly($bytes, 0, $bytes.Length)
            $null = $stream.ReadByte()
            if ($reader.Matches([IO.MemoryStream]::new($bytes))) {
                $where = if ($paths[$id]) { $paths[$id] } else { 'the top folder' }
                $by = Read-Git log --reverse --format=%h -t "--find-object=$id" $range | Select-Object -First 1
                # The top folder is part of the commit, not of its changes.
                if (-not $by) { $by = Read-Git log --reverse '--format=%h %T' $range | Where-Object { $_.EndsWith($id) } | Select-Object -First 1 | ForEach-Object { ($_ -split ' ')[0] } }
                throw "Private text in $where, as commit $by left it. A later commit does not take it out of the history."
            }
            $count++
        }
        if ($count -ne $paths.Count) { throw "Read $count of $($paths.Count) objects." }
    } finally { $stream.Dispose() }
} finally { Remove-Item -LiteralPath $scratch, "$scratch.objects" -Force -ErrorAction SilentlyContinue }
Write-Output "Checked $($commits.Count) commits and $count files and folders of them."
