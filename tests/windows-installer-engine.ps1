# Fast smoke test for the PowerShell-backed Windows installer execution engine.
# It uses tiny non-installing cmd fixtures so it can run before ISCC/MSI tests.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\scripts\windows-installer-engine.ps1')

$inno = Get-AtlasInstallerArguments -InstallerPath 'setup.exe' -InstallerKind 'inno' -ExtraArguments @('/DIR="C:\Apps\Atlas"')
foreach ($flag in @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-')) {
    if ($inno -notcontains $flag) { throw "Inno silent policy missing $flag" }
}
if ($inno -notcontains '/DIR="C:\Apps\Atlas"') { throw 'Inno custom argument was not preserved' }
$msi = Get-AtlasInstallerArguments -InstallerPath 'atlas.msi' -InstallerKind 'msi' -ExtraArguments @('/L*v', 'install.log')
foreach ($flag in @('/qn', '/norestart', '/i')) {
    if ($msi -notcontains $flag) { throw "MSI silent policy missing $flag" }
}

$cmd = Join-Path $env:SystemRoot 'System32\cmd.exe'
$code = Invoke-AtlasInstallerEngine -FilePath $cmd -ArgumentList @('/d', '/c', 'exit', '0') -Kind raw -Label 'Test installation' -NoAnimation
if ($code -ne 0) { throw "Expected success fixture to return 0, got $code" }
$code = Invoke-AtlasInstallerEngine -FilePath $cmd -ArgumentList @('/d', '/c', 'exit', '7') -Kind raw -Label 'Test failure' -NoAnimation -AllowFailure
if ($code -ne 7) { throw "Expected failure fixture to return 7, got $code" }
$threw = $false
try {
    Invoke-AtlasInstallerEngine -FilePath $cmd -ArgumentList @('/d', '/c', 'exit', '7') -Kind raw -Label 'Test failure' -NoAnimation | Out-Null
} catch { $threw = $true }
if (-not $threw) { throw 'Non-zero installer exit was not reported as an error' }
Write-Output 'Installer engine: silent arguments, success and failure propagation passed.'
