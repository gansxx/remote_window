param(
    [string]$TargetExe = "",
    [string]$ShortcutName = "Remote Window",
    [string]$IconPath = ""
)

$ErrorActionPreference = "Stop"

if ([string]::IsNullOrWhiteSpace($TargetExe)) {
    $sideBySide = Join-Path $PSScriptRoot "RemoteWindow.WinUI.exe"
    $repoPublish = Join-Path (Split-Path $PSScriptRoot -Parent) "target\winui-publish\RemoteWindow.WinUI.exe"
    if (Test-Path $sideBySide) {
        $TargetExe = $sideBySide
    } elseif (Test-Path $repoPublish) {
        $TargetExe = $repoPublish
    } else {
        throw "Could not find RemoteWindow.WinUI.exe. Pass -TargetExe explicitly."
    }
}

$TargetExe = (Resolve-Path $TargetExe).Path
$targetDir = Split-Path $TargetExe -Parent

if ([string]::IsNullOrWhiteSpace($IconPath)) {
    $candidateIcon = Join-Path $targetDir "Assets\app_icon.ico"
    if (Test-Path $candidateIcon) {
        $IconPath = (Resolve-Path $candidateIcon).Path
    } else {
        $IconPath = "$TargetExe,0"
    }
}

$desktop = [Environment]::GetFolderPath("Desktop")
$shortcutPath = Join-Path $desktop "$ShortcutName.lnk"

$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($shortcutPath)
$shortcut.TargetPath = $TargetExe
$shortcut.WorkingDirectory = $targetDir
$shortcut.IconLocation = $IconPath
$shortcut.Description = "Remote Window - Low-latency Remote Desktop (WinUI 3 + Rust)"
$shortcut.Save()

Write-Output "Created shortcut: $shortcutPath"
Write-Output "  Target: $TargetExe"
Write-Output "  WorkingDirectory: $targetDir"
Write-Output "  IconLocation: $IconPath"
