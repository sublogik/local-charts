# What no public file or commit may hold: this computer's paths and names, and words given by the
# owner. Test-LocalPayload.ps1 looks for it in a release, Test-LocalHistory.ps1 in the commits behind it.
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

function Get-PrivateMarkers([string] $Repository, [string[]] $PrivateWords) {
    $markers = @()
    foreach ($path in @($env:USERPROFILE, $Repository, $env:LOCALAPPDATA, $env:APPDATA, $env:TEMP)) {
        if ($path -and $path.Length -gt 6) {
            $markers += $path, $path.Replace('\','/'), $path.Replace('\','\\')
        }
    }
    # Never print marker values or store them in the distribution.
    if ($env:USERNAME.Length -ge 5 -and $env:USERNAME -notmatch '^(Administrator|Default|Public|Runner|Builder|Developer|Windows)$') {
        $markers += $env:USERNAME
    }
    if (Test-Path -LiteralPath (Join-Path $Repository '.git')) {
        $remote = if (@(git -C $Repository remote) -contains 'origin') { git -C $Repository remote get-url origin }
        if ($remote -match 'github\.com[/:]([^/]+)/([^/]+?)(?:\.git)?/?$' -and $Matches[1] -ne 'degenview' -and
            -not ($Matches[1] -eq 'sublogik' -and $Matches[2] -eq 'local-charts')) {
            $markers += $Matches[1] + '/' + $Matches[2]
            if ($Matches[1].Length -ge 7) { $markers += $Matches[1] }
        }
        $mail = git -C $Repository config --get user.email
        if ($mail -and $mail -notmatch '@example\.') { $markers += $mail }
    }
    return @($markers + $PrivateWords | Where-Object { $_ } | Select-Object -Unique)
}
