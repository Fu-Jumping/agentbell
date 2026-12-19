param(
    [string]$Out = (Join-Path $PSScriptRoot 'win-shot.png')
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class WinCap {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdc, uint flags);
  public struct RECT { public int Left, Top, Right, Bottom; }
}
'@
[WinCap]::SetProcessDPIAware() | Out-Null

$proc = Get-Process agentbell -ErrorAction Stop | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
if (-not $proc) { throw "agentbell 主窗口句柄为 0" }
$hwnd = $proc.MainWindowHandle

$r = New-Object WinCap+RECT
[WinCap]::GetWindowRect($hwnd, [ref]$r) | Out-Null
$w = $r.Right - $r.Left
$h = $r.Bottom - $r.Top
Write-Host ("window rect: {0},{1} {2}x{3}" -f $r.Left, $r.Top, $w, $h)

$bmp = New-Object System.Drawing.Bitmap $w, $h
$g = $null
$hdc = [IntPtr]::Zero
try {
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $hdc = $g.GetHdc()
    [WinCap]::PrintWindow($hwnd, $hdc, 2) | Out-Null   # 2 = PW_RENDERFULLCONTENT
    $g.ReleaseHdc($hdc)
    $hdc = [IntPtr]::Zero
    $bmp.Save($Out)
} finally {
    if ($g -and $hdc -ne [IntPtr]::Zero) { $g.ReleaseHdc($hdc) }
    if ($g) { $g.Dispose() }
    if ($bmp) { $bmp.Dispose() }
}
Write-Host "saved $Out"
