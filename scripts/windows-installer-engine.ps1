# PowerShell-backed execution adapter for silent Windows installer processes.
# The Inno/MSI packages remain signed native artifacts; this engine owns the
# uniform silent argument policy, timeout handling, exit-code checks and the
# terminal progress animation used by the desktop packaging tests.
[CmdletBinding()]
param(
    [string]$Installer,
    [AllowNull()][AllowEmptyCollection()][string[]]$Arguments,
    [ValidateSet('inno', 'msi', 'raw')][string]$Kind = 'inno',
    [int]$TimeoutSeconds = 180,
    [string]$Label = 'Installation Atlas Commerce',
    [switch]$NoAnimation,
    [switch]$AllowFailure
)

$ErrorActionPreference = 'Stop'

function Get-AtlasInstallerArguments {
    param(
        [string]$InstallerPath,
        [string]$InstallerKind,
        [AllowNull()][AllowEmptyCollection()][string[]]$ExtraArguments
    )
    if ($InstallerKind -eq 'raw') { return @($ExtraArguments) }
    if ($InstallerKind -eq 'msi') {
        return @('/i', ('"' + $InstallerPath + '"'), '/qn', '/norestart') + @($ExtraArguments)
    }
    $effective = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-')
    foreach ($argument in @($ExtraArguments)) {
        if ($argument -match '^/(VERYSILENT|SILENT|SUPPRESSMSGBOXES|NORESTART|SP-)\b') { continue }
        $effective += $argument
    }
    return $effective
}

function Write-AtlasProgress {
    param(
        [string]$Text,
        [int]$Frame,
        [int]$ElapsedSeconds,
        [int]$Width = 26,
        [switch]$NoAnimation
    )
    $redirected = $true
    try { $redirected = [Console]::IsOutputRedirected } catch { }
    if ($NoAnimation -or $redirected) {
        if ($ElapsedSeconds -eq 0 -or ($ElapsedSeconds % 5) -eq 0) {
            Write-Host ("{0}… {1}s" -f $Text, $ElapsedSeconds)
        }
        return
    }
    $head = $Frame % ($Width * 2)
    if ($head -ge $Width) { $head = ($Width * 2) - $head - 1 }
    $bar = ''
    for ($index = 0; $index -lt $Width; $index++) {
        if ([Math]::Abs($index - $head) -le 2) { $bar += '=' } else { $bar += ' ' }
    }
    $line = "{0} [{1}] {2}s" -f $Text, $bar, $ElapsedSeconds
    [Console]::Write("`r" + $line)
}

function Invoke-AtlasInstallerEngine {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [AllowNull()][AllowEmptyCollection()][string[]]$ArgumentList,
        [ValidateSet('inno', 'msi', 'raw')][string]$Kind = 'inno',
        [int]$TimeoutSeconds = 180,
        [string]$Label = 'Installation Atlas Commerce',
        [switch]$NoAnimation,
        [switch]$AllowFailure
    )
    $effective = Get-AtlasInstallerArguments -InstallerPath $FilePath -InstallerKind $Kind -ExtraArguments $ArgumentList
    $executable = $FilePath
    if ($Kind -eq 'msi') {
        $executable = Join-Path $env:SystemRoot 'System32\msiexec.exe'
    }
    if (-not (Test-Path -LiteralPath $executable)) { throw "Installer executable missing: $executable" }
    Write-Host ("{0} (silencieux)…" -f $Label)
    $started = Get-Date
    if (@($effective).Count -gt 0) {
        $process = Start-Process -FilePath $executable -ArgumentList $effective -PassThru -WindowStyle Hidden
    } else {
        $process = Start-Process -FilePath $executable -PassThru -WindowStyle Hidden
    }
    $frame = 0
    $lastReport = -1
    $interactive = -not $NoAnimation
    if ($interactive) { try { $interactive = -not [Console]::IsOutputRedirected } catch { $interactive = $false } }
    try {
        while (-not $process.WaitForExit(120)) {
            $elapsed = [int]((Get-Date) - $started).TotalSeconds
            if ($null -eq $process.Handle) { break }
            if ($interactive) {
                Write-AtlasProgress -Text $Label -Frame $frame -ElapsedSeconds $elapsed
            } elseif (($elapsed - $lastReport) -ge 5 -or $lastReport -lt 0) {
                Write-Host ("{0}… {1}s" -f $Label, $elapsed)
                $lastReport = $elapsed
            }
            $frame += 1
            if ($elapsed -gt $TimeoutSeconds) {
                throw ("{0} timed out after {1}s" -f $Label, $TimeoutSeconds)
            }
        }
        $process.WaitForExit()
        $elapsedTotal = [int]((Get-Date) - $started).TotalSeconds
        if ($interactive) { [Console]::Write("`r" + (' ' * 90) + "`r") }
        $code = $process.ExitCode
        if ($code -ne 0 -and -not $AllowFailure) {
            throw ("{0} failed with exit code {1}" -f $Label, $code)
        }
        Write-Host ("{0}: code {1} en {2}s" -f $Label, $code, $elapsedTotal)
        return $code
    } finally {
        if (-not $process.HasExited) {
            try { $process.Kill() } catch { }
        }
        $process.Dispose()
    }
}

if ($MyInvocation.InvocationName -ne '.') {
    if ([string]::IsNullOrWhiteSpace($Installer)) { throw '-Installer is required' }
    $code = Invoke-AtlasInstallerEngine -FilePath $Installer -ArgumentList $Arguments -Kind $Kind `
        -TimeoutSeconds $TimeoutSeconds -Label $Label -NoAnimation:$NoAnimation -AllowFailure:$AllowFailure
    exit $code
}
