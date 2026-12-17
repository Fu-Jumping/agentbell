#!/usr/bin/env bash
# AgentBell macOS / Linux 打包脚本
# 用法: bash scripts/package.sh
# 产物: dist/agentbell-<版本>-<os>-<arch>/ 及 dist/agentbell-<版本>-<os>-<arch>.tar.gz
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

# 从 Cargo.toml 的 [workspace.package] 段解析版本号
version="$(awk '
    /^\[workspace\.package\]/ { in_pkg = 1; next }
    /^\[/ { in_pkg = 0 }
    in_pkg && $1 == "version" {
        sub(/^version[[:space:]]*=[[:space:]]*"/, "", $0)
        sub(/".*$/, "", $0)
        print
        exit
    }
' Cargo.toml)"
if [ -z "$version" ]; then
    echo "错误: 无法从 Cargo.toml 的 [workspace.package] 段解析版本号" >&2
    exit 1
fi
echo "版本号: $version"

# 编译发布版
cargo build --release

# 识别系统与 CPU 架构，统一转成小写
os="$(uname -s | tr '[:upper:]' '[:lower:]')"
arch="$(uname -m | tr '[:upper:]' '[:lower:]')"

# 准备产物目录
stage="dist/agentbell-${version}-${os}-${arch}"
rm -rf "$stage"
mkdir -p "$stage"

# 复制三个程序本体
cp target/release/agentbell target/release/agentbell-cli target/release/agentbell-mcp "$stage/"

# 复制伴随文件
cp README.md LICENSE "$stage/"
cp -R skills "$stage/"
# 中文首页与两份跨平台文档（仓库里的文档配对检查保证它们成对存在）
cp README.zh-CN.md "$stage/"
mkdir -p "$stage/docs/zh-CN"
cp docs/cross-platform.md "$stage/docs/"
cp docs/zh-CN/cross-platform.md "$stage/docs/zh-CN/"

# 生成安装说明（英文版 INSTALL.txt 与中文版 INSTALL.zh-CN.txt 内容一一对应）
cat > "$stage/INSTALL.txt" <<EOF
AgentBell ${version} (${os}-${arch}) Installation Guide
=======================================================

1. Install:
   ./agentbell-cli setup
   Note: macOS / Linux do not support automatic autostart registration yet.
   Add agentbell to your login autostart manually (LaunchAgent on macOS,
   XDG Autostart on Linux). See docs/cross-platform.md and
   docs/zh-CN/cross-platform.md for details.

2. Start the desktop app:
   After the setup above, launch agentbell from the install directory.

3. Connect your AI assistant (pick any one):
   ./agentbell-cli install --agent zcode
   ./agentbell-cli install --agent claudecode
   ./agentbell-cli install --agent qodercn
   ./agentbell-cli install --agent workbuddy
   ./agentbell-cli install --agent codex
   ./agentbell-cli install --agent trae
   ./agentbell-cli install --agent dsh

4. Self check:
   ./agentbell-cli doctor

5. Uninstall:
   agentbell-cli uninstall-app is Windows-only for now. On macOS / Linux,
   quit the app and delete its data directory (the install directory bin/ is
   inside it). The location is listed in README.md.

6. Documentation:
   README.md (English) and README.zh-CN.md (Simplified Chinese) at the root of this package
EOF

cat > "$stage/INSTALL.zh-CN.txt" <<EOF
AgentBell ${version} (${os}-${arch}) 安装说明
=============================================

1. 完成安装:
   ./agentbell-cli setup
   注意: macOS / Linux 暂不支持自动注册开机自启，需自行将 agentbell 加入登录
   自启动（macOS 用 LaunchAgent，Linux 用 XDG Autostart），
   具体做法参考 docs/cross-platform.md 与 docs/zh-CN/cross-platform.md。

2. 启动桌面程序:
   完成上面的 setup 后，从安装目录启动 agentbell。

3. 接入智能体（按需选择其一）:
   ./agentbell-cli install --agent zcode
   ./agentbell-cli install --agent claudecode
   ./agentbell-cli install --agent qodercn
   ./agentbell-cli install --agent workbuddy
   ./agentbell-cli install --agent codex
   ./agentbell-cli install --agent trae
   ./agentbell-cli install --agent dsh

4. 自检:
   ./agentbell-cli doctor

5. 卸载:
   agentbell-cli uninstall-app 目前仅支持 Windows。macOS / Linux 请先退出程序，
   再删除数据目录（安装目录 bin/ 就在里面），位置见 README.zh-CN.md。

6. 说明文档:
   压缩包根目录下的 README.md（英文）和 README.zh-CN.md（简体中文）
EOF

# 打成 tar.gz 压缩包
archive="dist/agentbell-${version}-${os}-${arch}.tar.gz"
tar czf "$archive" -C dist "agentbell-${version}-${os}-${arch}"

echo "打包完成，产物目录: $stage"
echo "打包完成，压缩包: $archive"
