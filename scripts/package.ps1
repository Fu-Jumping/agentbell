# AgentBell Windows 打包脚本
# 用法: ./scripts/package.ps1
# 产物: dist\agentbell-<版本>-win-x64\ 及 dist\agentbell-<版本>-win-x64.zip
$ErrorActionPreference = 'Stop'

$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $RepoRoot

# 从 Cargo.toml 的 [workspace.package] 段解析版本号
$CargoToml = Get-Content -Raw -LiteralPath (Join-Path $RepoRoot 'Cargo.toml')
if ($CargoToml -notmatch '(?ms)^\[workspace\.package\].*?^\s*version\s*=\s*"([^"]+)"') {
    throw "无法从 Cargo.toml 的 [workspace.package] 段解析版本号"
}
$Version = $Matches[1]
Write-Host "版本号: $Version"

# 编译发布版
cargo build --release
if ($LASTEXITCODE -ne 0) {
    throw "cargo build --release 失败，退出码 $LASTEXITCODE"
}

# 准备产物目录
$StageDir = Join-Path $RepoRoot "dist\agentbell-$Version-win-x64"
if (Test-Path -LiteralPath $StageDir) {
    Remove-Item -LiteralPath $StageDir -Recurse -Force
}
New-Item -ItemType Directory -Path $StageDir | Out-Null

# 复制三个程序本体
$ReleaseDir = Join-Path $RepoRoot 'target\release'
foreach ($bin in 'agentbell.exe', 'agentbell-cli.exe', 'agentbell-mcp.exe') {
    Copy-Item -LiteralPath (Join-Path $ReleaseDir $bin) -Destination $StageDir
}

# 复制伴随文件
Copy-Item -LiteralPath (Join-Path $RepoRoot 'README.md') -Destination $StageDir
Copy-Item -LiteralPath (Join-Path $RepoRoot 'LICENSE') -Destination $StageDir
Copy-Item -LiteralPath (Join-Path $RepoRoot 'skills') -Destination $StageDir -Recurse
Copy-Item -LiteralPath (Join-Path $RepoRoot 'docs\cross-platform-plan.md') -Destination $StageDir

# 生成安装说明
$InstallText = @"
AgentBell $Version (win-x64) 安装说明
=====================================

1. 完成安装并注册开机自启:
   agentbell-cli.exe setup

2. 启动桌面程序:
   从 %LOCALAPPDATA%\Programs\AgentBell 启动 agentbell.exe

3. 接入智能体（按需选择其一）:
   agentbell-cli.exe install --agent zcode
   agentbell-cli.exe install --agent claudecode
   agentbell-cli.exe install --agent qodercn
   agentbell-cli.exe install --agent workbuddy
   agentbell-cli.exe install --agent codex
   agentbell-cli.exe install --agent dsh

4. 自检:
   agentbell-cli.exe doctor
"@
Set-Content -LiteralPath (Join-Path $StageDir 'INSTALL.txt') -Value $InstallText -Encoding UTF8

# 打成 zip 压缩包
$ZipPath = Join-Path $RepoRoot "dist\agentbell-$Version-win-x64.zip"
Compress-Archive -Path $StageDir -DestinationPath $ZipPath -Force

Write-Host "打包完成，产物目录: $StageDir"
Write-Host "打包完成，压缩包: $ZipPath"
