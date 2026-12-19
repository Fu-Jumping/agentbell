# AgentBell Windows 打包脚本
# 用法: ./scripts/package.ps1
# 产物: dist\agentbell-<版本>-win-<架构>\、dist\agentbell-<版本>-win-<架构>.zip 及 dist\SHA256SUMS.txt
$ErrorActionPreference = 'Stop'

$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $RepoRoot

# 从 Cargo.toml 的 [workspace.package] 段解析版本号（遇下一个节头停止）
$InPkg = $false
$Version = $null
foreach ($Line in (Get-Content -LiteralPath (Join-Path $RepoRoot 'Cargo.toml'))) {
    if ($Line -match '^\s*\[workspace\.package\]\s*$') {
        $InPkg = $true
        continue
    }
    if ($Line -match '^\s*\[') {
        $InPkg = $false
        continue
    }
    if ($InPkg -and $Line -match '^\s*version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
        break
    }
}
if (-not $Version) {
    throw "无法从 Cargo.toml 的 [workspace.package] 段解析版本号"
}
Write-Host "版本号: $Version"

# 动态识别当前架构
$RawArch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
$Arch = switch ($RawArch) {
    'x64'   { 'x64' }
    'arm64' { 'arm64' }
    default { $RawArch }
}
$TargetTag = "win-$Arch"
Write-Host "目标平台: $TargetTag"

# 编译发布版
cargo build --release --locked
if ($LASTEXITCODE -ne 0) {
    throw "cargo build --release --locked 失败，退出码 $LASTEXITCODE"
}

# 准备产物目录
$DistDir = Join-Path $RepoRoot 'dist'
$StageName = "agentbell-$Version-$TargetTag"
$StageDir = Join-Path $DistDir $StageName
if (Test-Path -LiteralPath $StageDir) {
    Remove-Item -LiteralPath $StageDir -Recurse -Force
}
New-Item -ItemType Directory -Path $StageDir -Force | Out-Null

# 复制三个程序本体
$ReleaseDir = Join-Path $RepoRoot 'target\release'
foreach ($bin in 'agentbell.exe', 'agentbell-cli.exe', 'agentbell-mcp.exe') {
    Copy-Item -LiteralPath (Join-Path $ReleaseDir $bin) -Destination $StageDir
}

# 复制伴随文件
Copy-Item -LiteralPath (Join-Path $RepoRoot 'README.md') -Destination $StageDir
Copy-Item -LiteralPath (Join-Path $RepoRoot 'LICENSE') -Destination $StageDir
Copy-Item -LiteralPath (Join-Path $RepoRoot 'skills') -Destination $StageDir -Recurse
# 中文首页与两份跨平台文档（仓库里的文档配对检查保证它们成对存在）
Copy-Item -LiteralPath (Join-Path $RepoRoot 'README.zh-CN.md') -Destination $StageDir
New-Item -ItemType Directory -Path (Join-Path $StageDir 'docs/zh-CN') -Force | Out-Null
Copy-Item -LiteralPath (Join-Path $RepoRoot 'docs\cross-platform.md') -Destination (Join-Path $StageDir 'docs')
Copy-Item -LiteralPath (Join-Path $RepoRoot 'docs\zh-CN\cross-platform.md') -Destination (Join-Path $StageDir 'docs\zh-CN')
# 复制更新记录、贡献指南与安全说明（若仓库中存在）
foreach ($doc in 'CHANGELOG.md', 'CONTRIBUTING.md', 'CONTRIBUTING.zh-CN.md', 'SECURITY.md') {
    $DocPath = Join-Path $RepoRoot $doc
    if (Test-Path -LiteralPath $DocPath) {
        Copy-Item -LiteralPath $DocPath -Destination $StageDir
    }
}

# 生成安装说明（英文版 INSTALL.txt 与中文版 INSTALL.zh-CN.txt 内容一一对应）
$InstallEnText = @"
AgentBell $Version ($TargetTag) Installation Guide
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
   agentbell-cli.exe uninstall-app --yes
   (Without --yes it only previews the plan.) It also stops the running bridge service;
   files locked by AI assistants are listed in the output's "residual" field - close the
   assistants, then delete them by hand.

6. Documentation:
   README.md (English) and README.zh-CN.md (Simplified Chinese) at the root of this package
"@
Set-Content -LiteralPath (Join-Path $StageDir 'INSTALL.txt') -Value $InstallEnText -Encoding UTF8

$InstallZhText = @"
AgentBell $Version ($TargetTag) 安装说明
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
   agentbell-cli.exe uninstall-app --yes
   （不加 --yes 只会预览计划，不会实际删除。）会一并结束正在运行的对话接入小进程；
   被 AI 助手占用而删不掉的文件会列在输出的 residual 字段里，关闭 AI 助手后手动删除即可。

6. 说明文档:
   压缩包根目录下的 README.md（英文）和 README.zh-CN.md（简体中文）
"@
Set-Content -LiteralPath (Join-Path $StageDir 'INSTALL.zh-CN.txt') -Value $InstallZhText -Encoding UTF8

# 打成 zip 压缩包
$ZipName = "$StageName.zip"
$ZipPath = Join-Path $DistDir $ZipName
if (Test-Path -LiteralPath $ZipPath) {
    Remove-Item -LiteralPath $ZipPath -Force
}
Compress-Archive -LiteralPath $StageDir -DestinationPath $ZipPath -Force

# 生成 SHA-256 校验文件（无 BOM UTF-8，兼容 sha256sum -c）
$Hash = (Get-FileHash -LiteralPath $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$SumsPath = Join-Path $DistDir 'SHA256SUMS.txt'
[System.IO.File]::WriteAllText($SumsPath, "$Hash  $ZipName`n", [System.Text.UTF8Encoding]::new($false))

Write-Host "打包完成，产物目录: $StageDir"
Write-Host "打包完成，压缩包: $ZipPath"
Write-Host "校验文件: $SumsPath"
