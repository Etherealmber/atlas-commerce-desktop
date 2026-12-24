# Exercise two real silent Inno installations on a disposable CI runner.
# This does not test the GitHub updater handoff or migrate existing MSI copies.
param(
    [Parameter(Mandatory = $true)][string]$Compiler,
    [Parameter(Mandatory = $true)][string]$Binary,
    [Parameter(Mandatory = $true)][string]$CurrentSetup
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'windows-health-fixture.ps1')
. (Join-Path $PSScriptRoot '..\scripts\windows-installer-engine.ps1')
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$work = Join-Path $env:RUNNER_TEMP ('atlas-upgrade-' + [guid]::NewGuid().ToString('N'))
$install = Join-Path $work 'installed'
$build = Join-Path $work 'old-setup'
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{E74305A7-4960-45B6-93C9-CEA8D83B1517}_is1'
if (Test-Path $key) { throw 'Existing Atlas Inno install found; refusing to touch it.' }
New-Item -ItemType Directory -Force $build | Out-Null
$fixture = $null
try {
    $fixture = Start-AtlasHealthFixture $work
    & $Compiler '/DVersion=0.0.1' "/DBinaryX64=$Binary" "/DBinaryArm64=$Binary" "/DOutputDir=$build" (Join-Path $repo 'packaging\windows\atlas-commerce-desktop.iss')
    if ($LASTEXITCODE -ne 0) { throw "Old setup build failed: $LASTEXITCODE" }
    $old = Join-Path $build 'atlas-commerce-desktop-v0.0.1-setup.exe'
    # An unreachable origin must fail before installing any executable.
    $badArgs = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-', '/SERVERURL=http://127.0.0.1:1', "/DIR=`"$install`"")
    $badExit = Invoke-AtlasInstallerEngine -FilePath $old -ArgumentList $badArgs -Kind inno `
        -Label 'Installation avec serveur indisponible' -TimeoutSeconds 60 -NoAnimation -AllowFailure
    if ($badExit -eq 0 -or (Test-Path (Join-Path $install 'atlas-commerce-desktop.exe'))) {
        throw 'Unreachable server must block fresh installation.'
    }
    $url = $fixture.Url
    $first = $true
    foreach ($setup in @($old, $CurrentSetup)) {
        $setupArgs = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-', "/DIR=`"$install`"")
        if ($first) { $setupArgs += "/SERVERURL=$url" }
        $exitCode = Invoke-AtlasInstallerEngine -FilePath $setup -ArgumentList $setupArgs -Kind inno `
            -Label ("Installation de " + (Split-Path $setup -Leaf)) -TimeoutSeconds 120 -NoAnimation
        if ($exitCode -ne 0) { throw "Setup failed: $exitCode" }
        if (-not (Test-Path (Join-Path $install 'atlas-commerce-desktop.exe'))) { throw 'Installed executable missing' }
        if (-not (Test-Path (Join-Path $install 'web-dist\index.html'))) { throw 'Installed web-dist bundle missing' }
        $choiceFile = Join-Path $install 'server.json'
        if (-not (Test-Path $choiceFile)) { throw 'Installer did not provision a server' }
        $choice = Get-Content -Raw $choiceFile | ConvertFrom-Json
        if ($choice.url -ne $url) { throw "Server was changed by the upgrade: $($choice.url)" }
        if ($first) {
            # An unchanged server must not prevent an offline upgrade.
            Stop-Process -Id $fixture.Process.Id -ErrorAction SilentlyContinue
            $fixture = $null
        }
        $first = $false
        if (-not (Test-Path $key)) { throw 'Stable Inno uninstall registration missing' }
        $entry = Get-ItemProperty $key
        if ($entry.DisplayName -ne 'Atlas Commerce') { throw "Unexpected display name: $($entry.DisplayName)" }
        if ($entry.InstallLocation.TrimEnd('\') -ne $install.TrimEnd('\')) { throw 'Install location changed' }
    }
    $entries = @(Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall' | Where-Object { $_.PSChildName -like '*E74305A7-4960-45B6-93C9-CEA8D83B1517*' })
    if ($entries.Count -ne 1) { throw "Expected one Inno uninstall registration, found $($entries.Count)" }
    Write-Output 'Inno upgrade: two real silent installs, one registration, same executable path.'
}
finally {
    if ($fixture) { Stop-Process -Id $fixture.Process.Id -ErrorAction SilentlyContinue }
    $uninstaller = Join-Path $install 'unins000.exe'
    if (Test-Path $uninstaller) {
        $uninstallExit = Invoke-AtlasInstallerEngine -FilePath $uninstaller `
            -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART') -Kind inno `
            -Label 'Désinstallation de test' -NoAnimation -AllowFailure
        if ($uninstallExit -ne 0) { throw "Test uninstall failed: $uninstallExit" }
    }
    if (Test-Path $work) { Remove-Item -Recurse -Force $work }
}
