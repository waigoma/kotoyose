//! 項目の改名・削除に伴う toolset の参照の書き換え。純粋な変換だけを持ち、設定の一回の書き込みに含めて使う。
use crate::{components::Toolset, config::ConfigV2};

/// toolset が名前で参照する項目の種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolsetRef {
    Mcp,
    Prompt,
    Skill,
    /// 委譲先の alias。
    Delegate,
}

fn references(toolset: &mut Toolset, kind: ToolsetRef) -> &mut Vec<String> {
    match kind {
        ToolsetRef::Mcp => &mut toolset.mcps,
        ToolsetRef::Prompt => &mut toolset.prompts,
        ToolsetRef::Skill => &mut toolset.skills,
        ToolsetRef::Delegate => &mut toolset.delegates,
    }
}

/// 全 toolset の `mcps` / `prompts` / `skills` / `delegates` で `from` を `to` に置き換える。
pub fn rewrite_toolset_refs(config: &mut ConfigV2, kind: ToolsetRef, from: &str, to: &str) {
    for toolset in config.toolsets.values_mut() {
        for reference in references(toolset, kind)
            .iter_mut()
            .filter(|reference| reference.as_str() == from)
        {
            *reference = to.to_owned();
        }
    }
}

/// 全 toolset の `mcps` / `prompts` / `skills` / `delegates` から `name` を外す。
pub fn remove_toolset_refs(config: &mut ConfigV2, kind: ToolsetRef, name: &str) {
    for toolset in config.toolsets.values_mut() {
        references(toolset, kind).retain(|reference| reference != name);
    }
}
