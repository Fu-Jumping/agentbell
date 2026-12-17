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
# 中文首页与两份跨平台文档由文档施工另行生成，仓库里可能还没有，不存在时跳过并提醒
if (Test-Path -LiteralPath (Join-Path $RepoRoot 'README.zh-CN.md')) {
    Copy-Item -LiteralPath (Join-Path $RepoRoot 'README.zh-CN.md') -Destination $StageDir
} else {
    Write-Host "提醒: README.zh-CN.md 尚未生成，本次打包跳过复制"
}
if (Test-Path -LiteralPath (Join-Path $RepoRoot 'docs\cross-platform.md')) {
    New-Item -ItemType Directory -Path (Join-Path $StageDir 'docs') -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $RepoRoot 'docs\cross-platform.md') -Destination (Join-Path $StageDir 'docs')
} else {
    Write-Host "提醒: docs\cross-platform.md 尚未生成，本次打包跳过复制"
}
if (Test-Path -LiteralPath (Join-Path $RepoRoot 'docs\zh-CN\cross-platform.md')) {
    New-Item -ItemType Directory -Path (Join-Path $StageDir 'docs\zh-CN') -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $RepoRoot 'docs\zh-CN\cross-platform.md') -Destination (Join-Path $StageDir 'docs\zh-CN')
} else {
    Write-Host "提醒: docs\zh-CN\cross-platform.md 尚未生成，本次打包跳过复制"
}

# 生成安装说明（英文版 INSTALL.txt 与中文版 INSTALL.zh-CN.txt 内容一一对应）
$InstallEnText = @"
AgentBell $Version (win-x64) Installation Guide
===============================================

1. Install and register autostart:
   agentbell-cli.exe setup

2. Start the desktop app:
   Launch agentbell.exe from %LOCALAPPDATA%\Programs\AgentBell

3. Connect your AI assistant (pick any one):
   agentbell-cli.exe install --agent zcode
   agentbell-cli.exe install --agent claudecode
   agentbell-cli.exe install --agent qodercn
   agentbell-cli.exe install --agent workbuddy
   agentbell-cli.exe install --agent codex
   agentbell-cli.exe install --agent trae
   agentbell-cli.exe install --agent dsh

4. Self check:
   agentbell-cli.exe doctor

5. Uninstall the whole app:
   agentbell-cli.exe uninstall-app

6. Documentation:
   README.md (English) and README.zh-CN.md (Simplified Chinese) at the root of this package
"@
Set-Content -LiteralPath (Join-Path $StageDir 'INSTALL.txt') -Value $InstallEnText -Encoding UTF8

$InstallZhText = @"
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
   agentbell-cli.exe install --agent trae
   agentbell-cli.exe install --agent dsh

4. 自检:
   agentbell-cli.exe doctor

5. 卸载整个软件:
   agentbell-cli.exe uninstall-app

6. 说明文档:
   压缩包根目录下的 README.md（英文）和 README.zh-CN.md（简体中文）
"@
Set-Content -LiteralPath (Join-Path $StageDir 'INSTALL.zh-CN.txt') -Value $InstallZhText -Encoding UTF8

# 打成 zip 压缩包
$ZipPath = Join-Path $RepoRoot "dist\agentbell-$Version-win-x64.zip"
Compress-Archive -Path $StageDir -DestinationPath $ZipPath -Force

Write-Host "打包完成，产物目录: $StageDir"
Write-Host "打包完成，压缩包: $ZipPath"
