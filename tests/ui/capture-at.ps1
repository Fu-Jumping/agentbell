param(
    [int]$CursorX = 2600,
    [int]$CursorY = 200,
    [int]$CapX = 3167,
    [int]$CapY = 465,
    [int]$CapW = 460,
    [int]$CapH = 340,
    [string]$Out = "E:\project\code\agentbell\tests\ui\live-list5.png",
    [switch]$TriggerList
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class DpiAware {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
'@
[DpiAware]::SetProcessDPIAware() | Out-Null

# 记住原位置 → 挪到目标屏 → 触发 → 截图 → 还原
$orig = [System.Windows.Forms.Cursor]::Position
Write-Host ("orig cursor: {0},{1}" -f $orig.X, $orig.Y)

[System.Windows.Forms.Cursor]::Position = New-Object System.Drawing.Point($CursorX, $CursorY)
Start-Sleep -Milliseconds 400

if ($TriggerList) {
    & 'C:\Users\fzp\AppData\Local\Programs\AgentBell\agentbell-cli.exe' list | Out-Null
    Start-Sleep -Seconds 2
}

$bmp = New-Object System.Drawing.Bitmap $CapW, $CapH
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($CapX, $CapY, 0, 0, (New-Object System.Drawing.Size $CapW, $CapH))
$g.Dispose()
$bmp.Save($Out)
$bmp.Dispose()

[System.Windows.Forms.Cursor]::Position = $orig
Write-Host ("captured {0},{1} {2}x{3} -> {4}; cursor restored" -f $CapX, $CapY, $CapW, $CapH, $Out)
