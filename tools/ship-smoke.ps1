#Requires -Version 7.4
# Starts a built Local Charts on an empty profile, waits for its first drawn frame, and closes it.
#
#   pwsh tools/ship-smoke.ps1 -Exe <Local Charts.exe> -Version 1.10.0 -Work <folder> [-Result file.json]
#
# tools/ship.ps1 runs it; it also works on its own. It never touches the user's app or profile:
# - the program runs from a copy, with its data and cache in a folder of its own, deleted afterwards;
# - it opens on a separate Windows desktop, so no window appears and the keyboard focus never moves;
# - notifications and saved sign-ins are off, and every request goes to a closed local port;
# - it is held in a job object, so nothing it starts can outlive the check;
# - the registry keys the app can write are compared before and after, and a difference fails.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $Version,
    [Parameter(Mandatory)] [string] $Work,
    [string] $BuildId = 'desktop',
    [string] $Result,
    [ValidateRange(5, 300)] [int] $StartSeconds = 60,
    [ValidateRange(1, 60)] [int] $RunSeconds = 5
)
$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace LocalCharts {
    // Runs a program on its own desktop of the user's window station. Windows gives focus per
    // desktop, so a window there can never take it from the one the user is working on.
    public sealed class SeparateDesktop {
        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        struct Startup {
            public int cb; public string reserved; public string desktop; public string title;
            public int x, y, xSize, ySize, xChars, yChars, fill, flags;
            public short show, reserved2; public IntPtr reserved3, stdIn, stdOut, stdErr;
        }
        [StructLayout(LayoutKind.Sequential)]
        struct Started { public IntPtr process, thread; public int pid, tid; }
        [StructLayout(LayoutKind.Sequential)]
        struct Limits {
            public long processTime, jobTime; public uint flags; public UIntPtr minSet, maxSet;
            public uint active; public UIntPtr affinity; public uint priority, scheduling;
            public ulong io1, io2, io3, io4, io5, io6;
            public UIntPtr processMemory, jobMemory, peakProcess, peakJob;
        }
        delegate bool Visit(IntPtr window, IntPtr state);

        [DllImport("user32", CharSet = CharSet.Unicode, SetLastError = true)]
        static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr mode, uint flags, uint access, IntPtr security);
        [DllImport("user32", SetLastError = true)] static extern bool CloseDesktop(IntPtr desktop);
        [DllImport("user32", SetLastError = true)] static extern bool SetThreadDesktop(IntPtr desktop);
        [DllImport("user32")] static extern bool EnumDesktopWindows(IntPtr desktop, Visit visit, IntPtr state);
        [DllImport("user32")] static extern bool IsWindowVisible(IntPtr window);
        [DllImport("user32")] static extern IntPtr GetForegroundWindow();
        [DllImport("user32")] static extern uint GetWindowThreadProcessId(IntPtr window, out int pid);
        [DllImport("user32", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr window, StringBuilder text, int max);
        [DllImport("user32", SetLastError = true)] static extern bool PostMessageW(IntPtr window, uint message, IntPtr w, IntPtr l);
        [DllImport("user32")] static extern IntPtr SendMessageTimeoutW(IntPtr window, uint message, IntPtr w, IntPtr l, uint flags, uint ms, out IntPtr answer);
        [DllImport("kernel32", CharSet = CharSet.Unicode, SetLastError = true)]
        static extern bool CreateProcessW(string program, StringBuilder line, IntPtr a, IntPtr b, bool inherit, uint flags, IntPtr env, string folder, ref Startup startup, out Started started);
        [DllImport("kernel32")] static extern uint ResumeThread(IntPtr thread);
        [DllImport("kernel32")] static extern uint WaitForSingleObject(IntPtr handle, uint ms);
        [DllImport("kernel32")] static extern bool GetExitCodeProcess(IntPtr process, out uint code);
        [DllImport("kernel32")] static extern bool TerminateProcess(IntPtr process, uint code);
        [DllImport("kernel32")] static extern bool CloseHandle(IntPtr handle);
        [DllImport("kernel32", SetLastError = true)] static extern IntPtr CreateJobObjectW(IntPtr security, IntPtr name);
        [DllImport("kernel32", SetLastError = true)] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
        [DllImport("kernel32", SetLastError = true)] static extern bool SetInformationJobObject(IntPtr job, int kind, ref Limits limits, int size);

        public double WindowSeconds, FrameSeconds;
        public string Title = "", Problem = "";
        public uint ExitCode;
        public bool TookFocus;
        volatile int pid;
        volatile bool done;

        static Exception Failed(string what) { return new InvalidOperationException(what + " failed (" + Marshal.GetLastWin32Error() + ")."); }
        static Exception Stop(string why) { return new InvalidOperationException(why); }

        public void Run(string exe, string folder, string startupLog, int startSeconds, int runSeconds) {
            var worker = new Thread(() => {
                try { Drive(exe, folder, startupLog, startSeconds, runSeconds); }
                catch (Exception error) { Problem = error.Message; }
                finally { done = true; }
            });
            worker.Start();
            // This thread stays on the user's desktop and watches who has the focus there.
            while (!done) {
                int owner;
                GetWindowThreadProcessId(GetForegroundWindow(), out owner);
                if (pid != 0 && owner == pid) TookFocus = true;
                Thread.Sleep(20);
            }
            worker.Join();
        }

        void Drive(string exe, string folder, string startupLog, int startSeconds, int runSeconds) {
            string name = "LocalChartsShip" + Guid.NewGuid().ToString("N").Substring(0, 8);
            IntPtr desktop = CreateDesktopW(name, IntPtr.Zero, IntPtr.Zero, 0, 0x10000000, IntPtr.Zero);
            if (desktop == IntPtr.Zero) throw Failed("CreateDesktop");
            IntPtr job = IntPtr.Zero;
            var app = new Started();
            try {
                if (!SetThreadDesktop(desktop)) throw Failed("SetThreadDesktop");
                job = CreateJobObjectW(IntPtr.Zero, IntPtr.Zero);
                var limits = new Limits { flags = 0x2000 }; // kill on close
                if (job == IntPtr.Zero || !SetInformationJobObject(job, 9, ref limits, Marshal.SizeOf<Limits>())) throw Failed("The job object");
                var startup = new Startup { cb = Marshal.SizeOf<Startup>(), desktop = "WinSta0\\" + name };
                var clock = Stopwatch.StartNew();
                // Suspended, so that it is in the job before it runs.
                if (!CreateProcessW(exe, new StringBuilder("\"" + exe + "\""), IntPtr.Zero, IntPtr.Zero, false, 4, IntPtr.Zero, folder, ref startup, out app)) throw Failed("CreateProcess");
                if (!AssignProcessToJobObject(job, app.process)) { TerminateProcess(app.process, 1); throw Failed("AssignProcessToJobObject"); }
                pid = app.pid;
                ResumeThread(app.thread);

                while (WindowSeconds == 0 || FrameSeconds == 0) {
                    if (Quit(app.process, 30)) throw Stop("The app quit while starting, exit code " + ExitCode + ".");
                    if (WindowSeconds == 0 && Find(desktop) != IntPtr.Zero) WindowSeconds = clock.Elapsed.TotalSeconds;
                    if (FrameSeconds == 0 && Read(startupLog).Contains("first frame presented")) FrameSeconds = clock.Elapsed.TotalSeconds;
                    if (clock.Elapsed.TotalSeconds > startSeconds) throw Stop((WindowSeconds == 0 ? "No window" : "No drawn frame") + " after " + startSeconds + " s.");
                }
                if (Quit(app.process, (uint)runSeconds * 1000)) throw Stop("The app quit on its own, exit code " + ExitCode + ".");
                IntPtr window = Find(desktop);
                if (window == IntPtr.Zero) throw Stop("The window is gone.");
                var text = new StringBuilder(256);
                GetWindowTextW(window, text, text.Capacity);
                Title = text.ToString();
                IntPtr answer;
                if (SendMessageTimeoutW(window, 0, IntPtr.Zero, IntPtr.Zero, 2, 5000, out answer) == IntPtr.Zero) throw Stop("The window does not answer.");
                PostMessageW(window, 0x10, IntPtr.Zero, IntPtr.Zero); // WM_CLOSE
                if (!Quit(app.process, 20000)) throw Stop("The app did not close within 20 s.");
                if (ExitCode != 0) throw Stop("The app closed with exit code " + ExitCode + ".");
            } finally {
                if (job != IntPtr.Zero) CloseHandle(job);
                if (app.process != IntPtr.Zero) { WaitForSingleObject(app.process, 5000); CloseHandle(app.process); CloseHandle(app.thread); }
                CloseDesktop(desktop);
            }
        }

        bool Quit(IntPtr process, uint ms) {
            if (WaitForSingleObject(process, ms) != 0) return false;
            GetExitCodeProcess(process, out ExitCode);
            return true;
        }

        IntPtr Find(IntPtr desktop) {
            IntPtr found = IntPtr.Zero;
            EnumDesktopWindows(desktop, (window, state) => {
                int owner;
                GetWindowThreadProcessId(window, out owner);
                var text = new StringBuilder(8);
                if (owner != pid || !IsWindowVisible(window) || GetWindowTextW(window, text, 8) == 0) return true;
                found = window;
                return false;
            }, IntPtr.Zero);
            return found;
        }

        static string Read(string path) {
            try {
                using (var file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete))
                using (var reader = new StreamReader(file)) return reader.ReadToEnd();
            } catch (IOException) { return ""; }
        }
    }
}
'@

# Everything the app or its installer writes under HKCU, as "key|value" = data.
function Get-AppRegistry {
    $found = @{}
    $roots = @(
        'HKCU:\Software\Classes\localcharts-notification', 'HKCU:\Software\Classes\degenview-notification',
        'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run', 'HKCU:\Software\Microsoft\Windows\CurrentVersion\RunOnce',
        'HKCU:\Software\Classes\AppUserModelId', 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall'
    )
    foreach ($root in $roots) {
        $keys = @(Get-Item -LiteralPath $root -ErrorAction SilentlyContinue)
        if ($keys.Count) { $keys += @(Get-ChildItem -LiteralPath $root -Recurse -ErrorAction SilentlyContinue) }
        foreach ($key in $keys) {
            $found[$key.Name + '|'] = ''
            foreach ($name in $key.GetValueNames()) { $found[$key.Name + '|' + $name] = [string]$key.GetValue($name) }
        }
    }
    return $found
}

$run = Join-Path (New-Item -ItemType Directory -Force -Path $Work).FullName ('smoke-' + [guid]::NewGuid().ToString('N').Substring(0, 10))
$null = New-Item -ItemType Directory -Path $run
try {
    # A copy: the installer is made from the original meanwhile.
    $copy = Join-Path $run 'Local Charts.exe'
    Copy-Item -LiteralPath $Exe -Destination $copy
    $hash = (Get-FileHash -LiteralPath $copy -Algorithm SHA256).Hash.ToLowerInvariant()
    # Nothing of the caller's setup may reach the app. This script is its own process.
    Get-ChildItem Env: | Where-Object Name -Match '^(DEGENVIEW_.*|LOCAL_CHARTS_.*|(HTTPS?|ALL|NO)_PROXY)$' | ForEach-Object { Remove-Item "Env:$($_.Name)" }
    $env:DEGENVIEW_DATA_DIR = Join-Path $run 'data'
    $env:DEGENVIEW_CACHE_DIR = Join-Path $run 'cache'
    $env:DEGENVIEW_NO_NOTIFICATIONS = '1'
    $env:DEGENVIEW_NO_KEYCHAIN = '1'
    foreach ($name in 'HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY') { Set-Item "Env:$name" 'http://127.0.0.1:9' }

    $before = Get-AppRegistry
    $app = [LocalCharts.SeparateDesktop]::new()
    $log = Join-Path $env:DEGENVIEW_DATA_DIR 'startup.log'
    $app.Run($copy, $run, $log, $StartSeconds, $RunSeconds)
    $after = Get-AppRegistry

    $problems = @()
    if ($app.Problem) { $problems += $app.Problem }
    if ($app.TookFocus) { $problems += 'The app took the keyboard focus.' }
    foreach ($entry in $after.Keys) {
        if (-not $before.ContainsKey($entry) -or $before[$entry] -cne $after[$entry]) { $problems += "A registry entry was added or changed: $entry" }
    }
    foreach ($entry in $before.Keys) {
        if (-not $after.ContainsKey($entry)) { $problems += "A registry entry was removed: $entry" }
    }
    $lines = @(Get-Content -LiteralPath $log -ErrorAction SilentlyContinue)
    $wanted = "Local Charts $Version ($BuildId) "
    if (-not $lines.Count) { $problems += 'It wrote no startup log.' }
    elseif (-not $lines[0].StartsWith($wanted, [StringComparison]::Ordinal)) { $problems += "It reports '$($lines[0])' instead of '$wanted...'" }
    if ($problems) {
        $lines | Write-Output
        throw ('Smoke test failed. ' + ($problems -join ' '))
    }
    $report = [ordered]@{
        version = $Version; build = $BuildId; sha256 = $hash; title = $app.Title
        window_seconds = [math]::Round($app.WindowSeconds, 2); first_frame_seconds = [math]::Round($app.FrameSeconds, 2)
        closed_itself = $true; took_focus = $false; registry_changes = 0
    } | ConvertTo-Json -Compress
    if ($Result) { Set-Content -LiteralPath $Result -Value $report }
    Write-Output $report
} finally {
    foreach ($try in 1..20) {
        Remove-Item -LiteralPath $run -Recurse -Force -ErrorAction SilentlyContinue
        if (-not (Test-Path -LiteralPath $run)) { break }
        Start-Sleep -Milliseconds 250
    }
}
