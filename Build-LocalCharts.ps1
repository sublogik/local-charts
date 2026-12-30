# Build the local Windows desktop app. Only the neutral Share build goes into an installer.
[CmdletBinding()]
param(
    [switch] $Run,
    [switch] $Share,
    [switch] $Development,
    [ValidateRange(1, 32)] [int] $Jobs = 2
)
$ErrorActionPreference = 'Stop'
if ($Development -and -not $Share) { throw 'Use -Share to stage a development build.' }
if ($Run -and $Share) { throw 'The Share build only stages an executable. Omit -Run.' }
$vars = @('CARGO_ENCODED_RUSTFLAGS','CARGO_BUILD_BUILD_DIR','DEGENVIEW_BUILD_ID','RAYON_NUM_THREADS')
$original = @{}
foreach ($key in $vars) { $original[$key] = [Environment]::GetEnvironmentVariable($key) }
Push-Location -LiteralPath $PSScriptRoot
try {
    $target = Join-Path $PSScriptRoot 'target\desktop'
    $env:CARGO_BUILD_BUILD_DIR = Join-Path $target 'build-artifacts'
    $env:DEGENVIEW_BUILD_ID = if ($Development) { 'development' } elseif ($Share) { 'desktop' } else { 'local' }
    $env:RAYON_NUM_THREADS = "$Jobs"
    # Keep .cargo/config.toml's static CRT. Rust's last matching mapping wins.
    $flags = @('-C', 'target-feature=+crt-static')
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
    foreach ($rule in @(
        @($env:USERPROFILE, '/home/builder'),
        @($cargoHome, '/cargo'),
        @($rustupHome, '/rustup'),
        @($PSScriptRoot, '/source'),
        @($target, '/build')
    )) {
        $from = [IO.Path]::GetFullPath($rule[0])
        $to = $rule[1]
        foreach ($prefix in @($from, $from.Replace('\','/'), ('\\?\' + $from))) {
            $flags += "--remap-path-prefix=$prefix=$to"
        }
    }
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    $feature = if ($Share) { 'share-desktop' } else { 'personal-ibkr' }
    cargo build --locked --release --features $feature --bin local-charts --bin degenview-alert-agent --target-dir $target --jobs $Jobs
    if ($LASTEXITCODE -ne 0) { throw 'The Rust build failed. The previous executable has been kept.' }
    $folder = if ($Share) { 'target\share-payload' } else { 'dist' }
    $out = New-Item -ItemType Directory -Force -Path (Join-Path $PSScriptRoot $folder)
    $exe = Join-Path $out.FullName 'Local Charts.exe'
    $helper = Join-Path $out.FullName 'Local Charts Alerts.exe'
    $inUse = Get-Process -Name 'Local Charts', 'Local Charts Alerts' -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -in $exe, $helper }
    if ($inUse) { throw 'Close Local Charts and its alert helper before replacing them.' }
    $built = Join-Path $target 'release\local-charts.exe'
    $info = (Get-Item -LiteralPath $built).VersionInfo
    $edition = if ($Share) { 'Provider selection at first launch' } else { 'Personal Gateway layout' }
    if ($info.ProductName -ne 'Local Charts' -or $info.FileDescription -ne 'Local Charts' -or
        $info.OriginalFilename -ne 'Local Charts.exe' -or $info.Comments -ne $edition) {
        throw 'Unexpected desktop executable.'
    }
    $agent = Join-Path $target 'release\degenview-alert-agent.exe'
    Copy-Item -LiteralPath $agent -Destination $helper -Force
    Copy-Item -LiteralPath $built -Destination $exe -Force
    Write-Output $exe
    if ($Run) { Start-Process -FilePath $exe -WorkingDirectory $out.FullName }
} finally {
    foreach ($key in $vars) { [Environment]::SetEnvironmentVariable($key, $original[$key]) }
    Pop-Location
}
