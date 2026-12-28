# End-to-end check of the Windows installer as a local station, on a
# disposable machine (the CI runner): installs silently over a voltrus.exe
# that does not run (what a failed setup leaves), checks that the
# VoltrusSCADA service runs and answers on 127.0.0.1 with the station's
# credential, that the station folder is owned by Administrators and closed
# to Users but for station.toml, and that a second `voltrus station init`
# keeps both; installs again with the service running, as an upgrade does;
# starts the installed console with no arguments (local station
# mode signs in by itself) and captures the screen, then uninstalls silently
# and checks that the service is gone and the plant data kept. The station's
# password is never printed (masked in GitHub Actions).
# Usage: native/scripts/station-windows.ps1 -Installer <setup.exe> -Out <dir>
param(
    [Parameter(Mandatory)] [string] $Installer,
    [Parameter(Mandatory)] [string] $Out
)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$Installer = (Resolve-Path $Installer).Path
Add-Type -AssemblyName System.Windows.Forms, System.Drawing

$app = Join-Path $env:ProgramFiles 'Voltrus SCADA'
$voltrus = Join-Path $app 'voltrus.exe'
$console = Join-Path $app 'voltrus-native.exe'
$station = Join-Path $env:ProgramData 'Voltrus SCADA'
$serviceName = 'VoltrusSCADA'

function Save-Screen([string] $Name) {
    $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $bitmap = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
    $path = Join-Path $Out "$Name.png"
    $bitmap.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $graphics.Dispose(); $bitmap.Dispose()
    Write-Host "captured $Name ($($bounds.Width)x$($bounds.Height))"
}

# The station's logs, copied next to the screenshots (readable by
# administrators only on the machine).
function Save-StationLogs {
    $logs = Join-Path $station 'logs'
    if (Test-Path $logs) {
        Copy-Item -Recurse -Force $logs (Join-Path $Out 'station-logs')
    }
}

function Wait-Until([scriptblock] $Condition, [int] $Seconds, [string] $What) {
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        if (& $Condition) { return }
        Start-Sleep -Milliseconds 500
    }
    throw "timed out after $Seconds s waiting for $What"
}

# A file another process is still writing (the console's redirected stderr).
function Read-Shared([string] $Path) {
    if (-not (Test-Path $Path)) { return '' }
    $stream = [System.IO.File]::Open($Path, 'Open', 'Read', 'ReadWrite')
    try { return [System.IO.StreamReader]::new($stream).ReadToEnd() } finally { $stream.Dispose() }
}

try {
    # Install, as a fleet tool would, and return Setup's log. Setup must not
    # run the voltrus.exe it is about to replace: one that cannot start (built
    # before v0.74.5, on a PC without the Visual C++ runtime) makes Windows
    # show an error and wait for a click.
    function Install-Station([string] $Log) {
        $path = Join-Path $Out $Log
        $setup = Start-Process -FilePath $Installer -PassThru -ArgumentList @(
            '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=`"$path`""
        )
        $null = $setup.Handle
        if (-not $setup.WaitForExit(300000)) { throw "the installer did not end in 300 s; see $Log" }
        if ($setup.ExitCode -ne 0) { throw "the installer exited with code $($setup.ExitCode)" }
        $text = Get-Content $path -Raw
        $copied = $text.IndexOf('Installation process succeeded')
        if ($copied -lt 0) { throw "$Log does not say when the files were installed" }
        if ($text.Substring(0, $copied) -match 'Running ".*voltrus\.exe"') {
            throw "Setup ran the installed voltrus.exe before replacing it; see $Log"
        }
        $text
    }

    # What a failed setup leaves: a voltrus.exe that does not run, no service.
    New-Item -ItemType Directory -Force $app | Out-Null
    Set-Content $voltrus 'not a program'
    $log = Install-Station 'setup.log'
    if ($log -notmatch 'No VoltrusSCADA service to stop') { throw 'Setup did not look for the service itself' }
    if ((Get-Item $voltrus).Length -lt 1MB) { throw 'Setup did not replace the voltrus.exe that does not run' }
    Write-Host 'installed over a voltrus.exe that does not run'
    foreach ($file in $voltrus, $console, (Join-Path $app 'LICENSE')) {
        if (-not (Test-Path $file)) { throw "the installer did not install $file" }
    }

    # The service, as Windows and the server report it.
    Wait-Until {
        (Get-Service -Name $serviceName -ErrorAction SilentlyContinue).Status -eq 'Running'
    } 30 "the $serviceName service to run"
    & $voltrus service status
    if ($LASTEXITCODE -ne 0) { throw "voltrus service status exited with code $LASTEXITCODE (0 is running)" }
    Write-Host "service $serviceName is running"

    # It starts with Windows, not minutes later, and an upgrade
    # (`service install` again) takes the delay off an older install.
    $registry = "HKLM:\SYSTEM\CurrentControlSet\Services\$serviceName"
    function Assert-StartsWithWindows([string] $When) {
        $config = Get-ItemProperty $registry
        if ($config.Start -ne 2) { throw "$When the service's start type is $($config.Start), not 2 (automatic)" }
        if ($config.DelayedAutostart) { throw "$When the service is delayed auto-start" }
        foreach ($needed in 'Tcpip', 'Afd') {
            if ($config.DependOnService -notcontains $needed) { throw "$When the service does not depend on $needed" }
        }
    }
    Assert-StartsWithWindows 'after the install'
    & sc.exe config $serviceName start= delayed-auto depend= / | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "sc.exe config exited with code $LASTEXITCODE" }
    if ((Get-ItemProperty $registry).DelayedAutostart -ne 1) { throw 'could not set up an older, delayed install' }
    & $voltrus service install --dir $station
    if ($LASTEXITCODE -ne 0) { throw "a second voltrus service install exited with code $LASTEXITCODE" }
    Assert-StartsWithWindows 'after an upgrade'
    Write-Host 'the service starts with Windows, after an upgrade too'

    # The console's credential, never printed (masked in the Actions log).
    function Read-Credential {
        $credential = @{}
        foreach ($line in Get-Content (Join-Path $station 'station.toml')) {
            if ($line -match '^\s*(\w+)\s*=\s*"(.*)"\s*$') { $credential[$Matches[1]] = $Matches[2] }
        }
        foreach ($key in 'url', 'username', 'password') {
            if (-not $credential[$key]) { throw "station.toml has no $key" }
        }
        if ($env:GITHUB_ACTIONS) { Write-Host "::add-mask::$($credential.password)" }
        $credential
    }

    # The folder as `voltrus station init` leaves it: owned by Administrators,
    # closed to Users but for station.toml.
    $administrators = [System.Security.Principal.SecurityIdentifier]::new('S-1-5-32-544')
    $users = [System.Security.Principal.SecurityIdentifier]::new('S-1-5-32-545')
    function Test-UsersCanRead([string] $Path) {
        foreach ($rule in (Get-Acl $Path).Access) {
            $sid = $rule.IdentityReference.Translate([System.Security.Principal.SecurityIdentifier])
            if ($sid -eq $users -and $rule.AccessControlType -eq 'Allow' -and
                ([int] ($rule.FileSystemRights -band [System.Security.AccessControl.FileSystemRights]::ReadData)) -ne 0) {
                return $true
            }
        }
        return $false
    }
    function Assert-StationAccess {
        $owner = (Get-Acl $station).GetOwner([System.Security.Principal.SecurityIdentifier])
        if ($owner -ne $administrators) { throw "the station folder is owned by $owner, not BUILTIN\Administrators" }
        foreach ($closed in 'config.yaml', 'data.db') {
            if (Test-UsersCanRead (Join-Path $station $closed)) { throw "Users can read $closed" }
        }
        if (-not (Test-UsersCanRead (Join-Path $station 'station.toml'))) { throw 'Users cannot read station.toml' }
        Write-Host 'the station folder is owned by Administrators; config.yaml and data.db are closed to Users; station.toml is readable'
    }

    # The console's credential signs in to the server as an operator.
    function Assert-SignIn($Credential) {
        $body = @{ username = $Credential.username; password = $Credential.password } | ConvertTo-Json
        $login = Invoke-RestMethod -Method Post -Uri "$url/api/v1/auth/login" -ContentType 'application/json' -Body $body
        if (-not $login.ok) { throw 'the station credential did not sign in' }
        # Not an admin: every local account can read station.toml.
        if ($login.role -ne 'operator') { throw "the station user's role is $($login.role), not operator" }
        if ($login.must_change_password) { throw 'the station user must change its password' }
        Write-Host "signed in to $url as $($Credential.username)"
    }

    $credential = Read-Credential
    $url = $credential.url.TrimEnd('/')
    if (([uri] $url).Host -ne '127.0.0.1') { throw "the station answers on $url, not on 127.0.0.1" }
    Assert-StationAccess

    # `service start` returns once the server listens; the poll is a safety net.
    Wait-Until {
        try { (Invoke-WebRequest -Uri "$url/api/v1/health" -TimeoutSec 5).StatusCode -eq 200 } catch { $false }
    } 60 "$url/api/v1/health"
    Write-Host "$url/api/v1/health answers"
    Assert-SignIn $credential

    # Setting the station up again (as an upgrade does) keeps the credential
    # and the folder's access.
    & $voltrus station init --dir $station
    if ($LASTEXITCODE -ne 0) { throw "a second voltrus station init exited with code $LASTEXITCODE" }
    $again = Read-Credential
    if ($again.url -ne $credential.url -or $again.username -ne $credential.username -or
        $again.password -ne $credential.password) {
        throw 'a second voltrus station init changed the console credential'
    }
    Assert-StationAccess
    Assert-SignIn $again

    # An upgrade with the service running: Setup stops it, replaces the files
    # and starts it again, with the same credential.
    $before = (Get-CimInstance Win32_Service -Filter "Name='$serviceName'").ProcessId
    $log = Install-Station 'upgrade.log'
    if ($log -notmatch 'Stopped the VoltrusSCADA service') { throw 'the upgrade did not stop the running service' }
    Wait-Until {
        try { (Invoke-WebRequest -Uri "$url/api/v1/health" -TimeoutSec 5).StatusCode -eq 200 } catch { $false }
    } 60 "$url/api/v1/health after the upgrade"
    $after = (Get-CimInstance Win32_Service -Filter "Name='$serviceName'").ProcessId
    if (-not $after -or $after -eq $before) { throw "the upgrade did not restart the service (process $before, then $after)" }
    $upgraded = Read-Credential
    if ($upgraded.password -ne $credential.password) { throw 'the upgrade changed the console credential' }
    Assert-SignIn $upgraded
    Write-Host 'upgraded with the service running: stopped, replaced, started again'

    # The installed console with no arguments: local station mode signs in by
    # itself.
    $stderr = Join-Path $Out 'station.err.log'
    $running = Start-Process -FilePath $console -PassThru -WorkingDirectory $app `
        -RedirectStandardOutput (Join-Path $Out 'station.out.log') -RedirectStandardError $stderr
    try {
        Wait-Until {
            if ($running.HasExited) { throw "the console exited with code $($running.ExitCode)" }
            (Read-Shared $stderr).Contains('station: signed in to')
        } 60 'the console to sign in to the station'
        Write-Host 'the console signed in to the station'
        # The first page's data and layout.
        Start-Sleep -Seconds 8
        Save-Screen 'station'
        if ($running.HasExited) { throw "the console exited with code $($running.ExitCode)" }
    } finally {
        if (-not $running.HasExited) { Stop-Process -Id $running.Id -Force }
        $running.WaitForExit()
    }

    # Uninstall. The uninstaller hands over to a copy of itself in %TEMP%,
    # so its first process ends early: wait for the result instead.
    $uninstaller = Join-Path $app 'unins000.exe'
    $remove = Start-Process -FilePath $uninstaller -PassThru -Wait -ArgumentList @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=`"$(Join-Path $Out 'uninstall.log')`""
    )
    if ($remove.ExitCode -ne 0) { throw "the uninstaller exited with code $($remove.ExitCode)" }
    Wait-Until { -not (Get-Service -Name $serviceName -ErrorAction SilentlyContinue) } 120 "the $serviceName service to go"
    Wait-Until { -not (Test-Path $voltrus) -and -not (Test-Path $console) } 120 'the uninstaller to remove the binaries'
    Write-Host "service $serviceName is gone"
    foreach ($kept in 'config.yaml', 'data.db', 'station.toml') {
        if (-not (Test-Path (Join-Path $station $kept))) { throw "the uninstaller removed the plant data ($kept)" }
    }
    Write-Host "the plant data stays in $station"
} finally {
    Save-StationLogs
}
