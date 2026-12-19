//! 自动检查：两份技能说明（中英）都完整，且「语言 → 文件」的映射不写反。

use crate::{skill_markdown_for, SKILL_MD_EN, SKILL_MD_ZH};
use agentbell_core::i18n::Lang;

/// zh_cn / zh_tw 必须拿中文那份，en / ja / es 拿英文那份。
/// 按指针比对，保证映射真的一一指到对应文件，而不是内容恰好相同。
#[test]
fn skill_markdown_maps_lang_to_file() {
    for lang in [Lang::ZhCn, Lang::ZhTw] {
        assert!(
            std::ptr::eq(skill_markdown_for(lang), SKILL_MD_ZH),
            "{lang:?} 应映射到中文技能说明"
        );
    }
    for lang in [Lang::En, Lang::Ja, Lang::Es] {
        assert!(
            std::ptr::eq(skill_markdown_for(lang), SKILL_MD_EN),
            "{lang:?} 应映射到英文技能说明"
        );
    }
}

/// 两份文件都必须带 frontmatter（name: / description:），并且都提到五个 MCP 工具名。
#[test]
fn both_skill_files_have_frontmatter_and_all_five_tools() {
    for (name, md) in [("zh-CN", SKILL_MD_ZH), ("en", SKILL_MD_EN)] {
        assert!(
            md.starts_with("---\n") || md.starts_with("---\r\n"),
            "{name} 缺 frontmatter 开头"
        );
        assert!(md.contains("name: agentbell-notify"), "{name} 缺 name:");
        assert!(md.contains("description:"), "{name} 缺 description:");
        for tool in ["notify", "status", "ack", "list_pending", "mute"] {
            assert!(
                md.contains(&format!("`{tool}`")),
                "{name} 没提到工具 `{tool}`"
            );
        }
    }
}
