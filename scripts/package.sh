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
cp docs/cross-platform-plan.md "$stage/"

# 生成安装说明
cat > "$stage/INSTALL.txt" <<EOF
AgentBell ${version} (${os}-${arch}) 安装说明
=============================================

1. 完成安装:
   ./agentbell-cli setup
   注意: macOS / Linux 暂不支持自动注册开机自启，需自行将 agentbell 加入登录
   自启动（macOS 用 LaunchAgent，Linux 用 XDG Autostart），
   具体做法参考 docs/cross-platform-plan.md。

2. 启动桌面程序:
   完成上面的 setup 后，从安装目录启动 agentbell。

3. 接入智能体（按需选择其一）:
   ./agentbell-cli install --agent zcode
   ./agentbell-cli install --agent claudecode
   ./agentbell-cli install --agent qodercn
   ./agentbell-cli install --agent workbuddy
   ./agentbell-cli install --agent codex
   ./agentbell-cli install --agent dsh

4. 自检:
   ./agentbell-cli doctor
EOF

# 打成 tar.gz 压缩包
archive="dist/agentbell-${version}-${os}-${arch}.tar.gz"
tar czf "$archive" -C dist "agentbell-${version}-${os}-${arch}"

echo "打包完成，产物目录: $stage"
echo "打包完成，压缩包: $archive"
