#!/usr/bin/env bash
# AgentBell macOS / Linux 打包脚本
# 用法: bash scripts/package.sh
# 产物: dist/agentbell-<版本>-<os>-<arch>/、dist/agentbell-<版本>-<os>-<arch>.tar.gz 及 dist/SHA256SUMS.txt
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
cargo build --release --locked

# 识别系统与 CPU 架构，统一转成小写
os="$(uname -s | tr '[:upper:]' '[:lower:]')"
arch="$(uname -m | tr '[:upper:]' '[:lower:]')"

# 确定安装目录说明
if [ "$os" = "darwin" ]; then
    install_dir='~/Library/Application Support/AgentBell/bin'
else
    install_dir='${XDG_DATA_HOME:-$HOME/.local/share}/agentbell/bin'
fi

# 准备产物目录
stage_name="agentbell-${version}-${os}-${arch}"
stage="dist/${stage_name}"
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
# 复制更新记录、贡献指南与安全说明（若仓库中存在）
for doc in CHANGELOG.md CONTRIBUTING.md CONTRIBUTING.zh-CN.md SECURITY.md; do
    if [ -f "$doc" ]; then
        cp "$doc" "$stage/"
    fi
done

# 生成安装说明（英文版 INSTALL.txt 与中文版 INSTALL.zh-CN.txt 内容一一对应）
cat > "$stage/INSTALL.txt" <<EOF
AgentBell ${version} (${os}-${arch}) Installation Guide
=======================================================

1. Install:
   ./agentbell-cli setup
   Binaries are installed to: ${install_dir}
   Note: macOS / Linux do not support automatic autostart registration yet.
   Add agentbell to your login autostart manually (LaunchAgent on macOS,
   XDG Autostart on Linux). See docs/cross-platform.md and
   docs/zh-CN/cross-platform.md for details.

2. Start the desktop app:
   After the setup above, launch agentbell from: ${install_dir}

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
   程序会安装到: ${install_dir}
   注意: macOS / Linux 暂不支持自动注册开机自启，需自行将 agentbell 加入登录
   自启动（macOS 用 LaunchAgent，Linux 用 XDG Autostart），
   具体做法参考 docs/cross-platform.md 与 docs/zh-CN/cross-platform.md。

2. 启动桌面程序:
   完成上面的 setup 后，从 ${install_dir} 启动 agentbell。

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

# 打成 tar.gz 压缩包（禁用 macOS 扩展属性 ._ 文件）
archive_name="${stage_name}.tar.gz"
archive="dist/${archive_name}"
rm -f "$archive"
COPYFILE_DISABLE=1 tar czf "$archive" -C dist "$stage_name"

# 生成 SHA-256 校验文件
sums="dist/SHA256SUMS.txt"
if command -v sha256sum >/dev/null 2>&1; then
    (cd dist && sha256sum "$archive_name") > "$sums"
elif command -v shasum >/dev/null 2>&1; then
    (cd dist && shasum -a 256 "$archive_name") > "$sums"
else
    echo "错误: 未找到 sha256sum 或 shasum，无法生成校验文件" >&2
    exit 1
fi

echo "打包完成，产物目录: $stage"
echo "打包完成，压缩包: $archive"
echo "校验文件: $sums"
