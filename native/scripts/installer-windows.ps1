# Build the Windows installer (Inno Setup) from release binaries: the console
# and the server, installed as a local station (native/packaging/windows/
# voltrus-scada.iss). Installs or upgrades Inno Setup with Chocolatey when
# ISCC 6.3 or later is not on the machine. Needs Python 3: refuses binaries
# that need the Visual C++ runtime (check-windows-imports.py), which a clean
# Windows doesn't have. Writes the installer's path to the
# pipeline (everything else goes to the host).
# Usage: native/scripts/installer-windows.ps1 [-BinDir target/release] [-Out dist]
#          [-Version x.y.z (default: the server's version in Cargo.toml)]
#          [-Name voltrus-scada-windows-x86_64-setup] [-ExtraLicense path]
# -ExtraLicense: a further licence to install as LICENSE-Enterprise.txt (the
#   official Enterprise build's add-on licence).
param(
    [string] $BinDir = 'target/release',
    [string] $Out = 'dist',
    [string] $Version = '',
    [string] $Name = 'voltrus-scada-windows-x86_64-setup',
    [string] $ExtraLicense = ''
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$script = Join-Path $root 'native/packaging/windows/voltrus-scada.iss'
$BinDir = (Resolve-Path $BinDir).Path
foreach ($exe in 'voltrus-native.exe', 'voltrus.exe') {
    if (-not (Test-Path (Join-Path $BinDir $exe))) { throw "$exe is not in ${BinDir}: build the release first" }
}
# Here, not in a workflow, so every build that uses this packaging is checked.
python (Join-Path $PSScriptRoot 'check-windows-imports.py') `
    (Join-Path $BinDir 'voltrus-native.exe') (Join-Path $BinDir 'voltrus.exe') | Out-Host
if ($LASTEXITCODE -ne 0) { throw "check-windows-imports.py failed ($LASTEXITCODE): see above" }
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path

if (-not $Version) {
    $line = Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^version = "(.+)"' | Select-Object -First 1
    if (-not $line) { throw 'no version in Cargo.toml' }
    $Version = $line.Matches[0].Groups[1].Value
}
# Windows version resources take four numbers; a pre-release suffix is dropped.
if ($Version -notmatch '^(\d+)\.(\d+)\.(\d+)') { throw "version '$Version' is not x.y.z" }
$numeric = "$($Matches[1]).$($Matches[2]).$($Matches[3]).0"

# The script itself refuses Inno Setup older than 6.3 (`#if Ver < ...`), so
# the first compiler found is used; the real install wins over a shim.
function Find-Iscc {
    $candidates = @(
        (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
        (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe'),
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
        (Get-Command ISCC.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source)
    )
    foreach ($path in $candidates) {
        if ($path -and (Test-Path $path)) { return $path }
    }
    return $null
}

$iscc = Find-Iscc
if (-not $iscc) {
    Write-Host 'installing Inno Setup with Chocolatey'
    choco upgrade innosetup -y --no-progress | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "choco upgrade innosetup failed ($LASTEXITCODE)" }
    $iscc = Find-Iscc
    if (-not $iscc) { throw 'Inno Setup is not installed' }
}
Write-Host "Inno Setup: $iscc"

$defines = @("/DAppVersion=$Version", "/DAppNumericVersion=$numeric", "/DBinDir=$BinDir",
    "/DOutputDir=$Out", "/DOutputBaseFilename=$Name")
if ($ExtraLicense) {
    if (-not (Test-Path $ExtraLicense)) { throw "$ExtraLicense does not exist" }
    $defines += "/DExtraLicense=$((Resolve-Path $ExtraLicense).Path)"
}
& $iscc /Q @defines $script | Out-Host
if ($LASTEXITCODE -ne 0) { throw "ISCC failed ($LASTEXITCODE)" }
$installer = Join-Path $Out "$Name.exe"
if (-not (Test-Path $installer)) { throw "ISCC wrote no $installer" }
Write-Host "Built $installer ($Version)"
$installer
