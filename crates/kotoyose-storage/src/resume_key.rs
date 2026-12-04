/// ランタイム再開に使う保存キーの形式を管理する。
pub struct ResumeKey;

impl ResumeKey {
    /// 所有者と alias のバイト長を含め、会話キーに区切り文字があっても照合できる形にする。
    pub fn encode(owner: &str, conversation: &str, alias: &str) -> String {
        format!(
            "{}:{owner}:{conversation}:{}:{alias}",
            owner.len(),
            alias.len()
        )
    }

    pub(crate) fn belongs_to(stored: &str, key: &str) -> bool {
        if stored == key {
            return true;
        }
        // 再開用の既存キーは所有者と alias のバイト長を含む。
        let Some((owner_len, rest)) = stored.split_once(':') else {
            return false;
        };
        let Some(suffix) = owner_len
            .parse::<usize>()
            .ok()
            .and_then(|len| rest.get(len..))
            .and_then(|rest| rest.strip_prefix(':'))
            .and_then(|rest| rest.strip_prefix(key))
            .and_then(|rest| rest.strip_prefix(':'))
        else {
            return false;
        };
        suffix
            .split_once(':')
            .is_some_and(|(len, alias)| len == alias.len().to_string())
    }
}
#[cfg(test)]
mod tests {
    use super::ResumeKey;

    #[test]
    fn matches_exact_conversation_in_resume_keys() {
        let encoded = ResumeKey::encode("猫", "a:b", "x:yz");
        assert_eq!(encoded, "3:猫:a:b:4:x:yz");
        assert!(ResumeKey::belongs_to(&encoded, "a:b"));
        assert!(ResumeKey::belongs_to("a:b", "a:b"));
        assert!(!ResumeKey::belongs_to("3:猫:a:b:4:x:yz", "a"));
        assert!(!ResumeKey::belongs_to("3:猫:other:4:x:yz", "other:4"));
    }
}
