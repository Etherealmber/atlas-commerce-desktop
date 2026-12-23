# Verify that an isolated Windows profile with an installer-style HTTPS server
# launches the default Wry WebView shell, not the egui fallback for this launch.
$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class AtlasWebViewWindowSmoke {
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr hWnd, StringBuilder text, int count);
}
'@

$exe = (Resolve-Path 'target/release/atlas-commerce-desktop.exe').Path
$profile = Join-Path $env:RUNNER_TEMP ('atlas-webview-launch-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $profile | Out-Null
$oldAppData = $env:APPDATA
$oldLocalAppData = $env:LOCALAPPDATA
$oldServerUrl = $env:ATLAS_SERVER_URL
$env:APPDATA = Join-Path $profile 'roaming'
$env:LOCALAPPDATA = Join-Path $profile 'local'
$env:ATLAS_SERVER_URL = 'https://127.0.0.1:1'
New-Item -ItemType Directory -Path $env:APPDATA, $env:LOCALAPPDATA | Out-Null
$process = $null
try {
    $stderr = Join-Path $profile 'stderr.txt'
    $stdout = Join-Path $profile 'stdout.txt'
    $process = Start-Process -FilePath $exe -PassThru -RedirectStandardError $stderr -RedirectStandardOutput $stdout
    $deadline = [DateTime]::UtcNow.AddSeconds(60)
    $webviewLog = $false
    $title = ''
    $handle = [IntPtr]::Zero
    while ([DateTime]::UtcNow -lt $deadline) {
        $process.Refresh()
        if ($process.HasExited) { throw "App exited before opening its WebView window (exit $($process.ExitCode))." }
        $webviewLog = (Test-Path $stderr) -and
            (Select-String -Path $stderr -SimpleMatch 'Startup: launching the default Wry WebView shell' -Quiet)
        $handle = $process.MainWindowHandle
        if ($handle -ne [IntPtr]::Zero) {
            $text = New-Object System.Text.StringBuilder 256
            [void][AtlasWebViewWindowSmoke]::GetWindowText($handle, $text, $text.Capacity)
            $title = $text.ToString()
        }
        if ($webviewLog -and $handle -ne [IntPtr]::Zero -and [AtlasWebViewWindowSmoke]::IsWindowVisible($handle) -and $title.StartsWith('Atlas Commerce')) { break }
        Start-Sleep -Milliseconds 500
    }
    if (-not $webviewLog -or $handle -eq [IntPtr]::Zero -or -not [AtlasWebViewWindowSmoke]::IsWindowVisible($handle) -or -not $title.StartsWith('Atlas Commerce')) {
        throw "The default WebView shell did not open its visible window (title: '$title', webview log: $webviewLog)."
    }
    Write-Host "Default Wry WebView shell opened (PID $($process.Id))."
} catch {
    $detail = $_.Exception.Message -replace '[\r\n]', ' '
    Write-Host "::error title=Windows WebView launch smoke::$detail"
    foreach ($output in @('stdout.txt', 'stderr.txt')) {
        $path = Join-Path $profile $output
        if (Test-Path $path) { Get-Content $path -Tail 15 | ForEach-Object { Write-Host "::warning title=WebView process output::$($_ -replace '[\r\n]', ' ')" } }
    }
    throw
} finally {
    if ($null -ne $process) {
        $process.Refresh()
        if (-not $process.HasExited) { Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue }
    }
    $env:APPDATA = $oldAppData
    $env:LOCALAPPDATA = $oldLocalAppData
    if ($null -eq $oldServerUrl) { Remove-Item Env:ATLAS_SERVER_URL -ErrorAction SilentlyContinue } else { $env:ATLAS_SERVER_URL = $oldServerUrl }
    Remove-Item -LiteralPath $profile -Recurse -Force -ErrorAction SilentlyContinue
}
