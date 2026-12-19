//! 对外文档「成对规则」的自动检查：每份对外文档都要中英各一份、文件名一一对应，
//! 且章节标题结构一一对应（约定见 CONTRIBUTING.md 的文档成对规则）。
//!
//! 标题判定用最朴素的行级规则：行首 1～6 个 `#` 后跟一个空格算一级标题，
//! 不解析 Markdown 语法（不看代码块围栏、不看缩进）。
//! 两份文件只要按这个规则统计的各级数量相等就算配对成功；
//! 对不上时，失败信息指出是哪一对、哪一级、两边各几个。

use std::path::{Path, PathBuf};

/// 仓库根：本测试文件在 crates/core/tests/ 下，往上两级就是仓库根。
fn repo_root() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

/// docs/ 之外固定位置的成对文件（左边英文版，右边中文版）。
const FIXED_PAIRS: &[(&str, &str)] = &[
    ("README.md", "README.zh-CN.md"),
    ("CONTRIBUTING.md", "CONTRIBUTING.zh-CN.md"),
    (
        "skills/agentbell-notify/SKILL.md",
        "skills/agentbell-notify/SKILL.zh-CN.md",
    ),
];

fn read_repo_file(rel: &str) -> String {
    let path = repo_root().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("读取 {} 失败：{e}", path.display()))
}

/// 列出目录下的普通 `.md` 文件名（按名称排序，不含子目录）。
fn md_names(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    let entries =
        std::fs::read_dir(dir).unwrap_or_else(|e| panic!("读取目录 {} 失败：{e}", dir.display()));
    for entry in entries.flatten() {
        let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
        if !is_file {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".md") {
            names.push(name);
        }
    }
    names.sort();
    names
}

/// docs/ 下每份 `.md` 与 docs/zh-CN/ 下的同名文件组成一对。
fn docs_pairs(root: &Path) -> Vec<(String, String)> {
    md_names(&root.join("docs"))
        .into_iter()
        .map(|name| (format!("docs/{name}"), format!("docs/zh-CN/{name}")))
        .collect()
}

/// 按行级规则统计各级标题数量，返回下标 1..=6 对应各级数量的数组（下标 0 恒为 0）。
/// 跳过三反引号围栏代码块里的行（避免把脚本注释 `# comment` 误算成一级标题）；
/// 行首 7 个以上 `#`、`#` 后没有空格的行都不算标题。
fn heading_counts(text: &str) -> [usize; 7] {
    let mut counts = [0usize; 7];
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let bytes = line.as_bytes();
        let hashes = bytes.iter().take_while(|&&b| b == b'#').count();
        if (1..=6).contains(&hashes) && bytes.get(hashes) == Some(&b' ') {
            counts[hashes] += 1;
        }
    }
    counts
}

/// 开头几行里是否含有指向 target 的 Markdown 链接（`](` 后、`)` 前的目标以 target 结尾）。
fn head_contains_link_to(head: &str, target: &str) -> bool {
    head.split("](").skip(1).any(|rest| {
        rest.split_once(')')
            .is_some_and(|(dst, _)| dst.ends_with(target))
    })
}

#[test]
fn paired_doc_files_all_exist() {
    let root = repo_root();
    for (a, b) in FIXED_PAIRS {
        for rel in [*a, *b] {
            let path = root.join(rel);
            assert!(path.is_file(), "成对文档缺了一份：{}", path.display());
        }
    }
    // docs/ 下每个 .md 都要在 docs/zh-CN/ 有同名文件
    for (a, b) in docs_pairs(&root) {
        let path = root.join(&b);
        assert!(
            path.is_file(),
            "docs/zh-CN/ 里找不到 {} 的同名中文版：{}",
            a,
            path.display()
        );
    }
    // 反过来 docs/zh-CN/ 里也不能有多出来的 .md
    for name in md_names(&root.join("docs").join("zh-CN")) {
        let path = root.join("docs").join(&name);
        assert!(
            path.is_file(),
            "docs/zh-CN/ 里多出来的 {} 在 docs/ 下没有同名英文版：{}",
            name,
            path.display()
        );
    }
}

#[test]
fn paired_docs_heading_levels_match() {
    let root = repo_root();
    let mut pairs: Vec<(String, String)> = FIXED_PAIRS
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    pairs.extend(docs_pairs(&root));
    assert!(
        !pairs.is_empty(),
        "docs/ 下一份文档都没有，配对检查没跑起来"
    );

    for (a, b) in pairs {
        let counts_a = heading_counts(&read_repo_file(&a));
        let counts_b = heading_counts(&read_repo_file(&b));
        for level in 1..=6 {
            assert_eq!(
                counts_a[level], counts_b[level],
                "{} ↔ {} 第 {} 级标题数量不一致（{}：{} 个，{}：{} 个）",
                a, b, level, a, counts_a[level], b, counts_b[level]
            );
        }
    }
}

/// 两份说明文件的开头几行要互相链接（语言切换行）。
#[test]
fn readme_pair_link_to_each_other() {
    const HEAD_LINES: usize = 8;
    let en_head: String = read_repo_file("README.md")
        .lines()
        .take(HEAD_LINES)
        .collect::<Vec<_>>()
        .join("\n");
    let zh_head: String = read_repo_file("README.zh-CN.md")
        .lines()
        .take(HEAD_LINES)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        head_contains_link_to(&en_head, "README.zh-CN.md"),
        "README.md 开头 {HEAD_LINES} 行里没有指向 README.zh-CN.md 的链接"
    );
    assert!(
        head_contains_link_to(&zh_head, "README.md"),
        "README.zh-CN.md 开头 {HEAD_LINES} 行里没有指向 README.md 的链接"
    );
}
