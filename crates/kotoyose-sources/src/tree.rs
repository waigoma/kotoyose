//! 選別済みファイルのパス順の格納と内容照合。

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

/// 検証済みの相対パスをキーとするファイル集合。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileTree(BTreeMap<String, Vec<u8>>);

impl FileTree {
    /// 検証済みのパスに内容を格納し、同じパスの旧内容があれば返す。
    pub fn insert(&mut self, path: String, bytes: Vec<u8>) -> Option<Vec<u8>> {
        self.0.insert(path, bytes)
    }

    /// パスに対応するファイルの内容を返す。
    pub fn get(&self, path: &str) -> Option<&[u8]> {
        self.0.get(path).map(Vec::as_slice)
    }

    /// パスを辞書順に列挙する。
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// 指定したディレクトリ配下の相対パスでファイル集合を作る。空文字は全体を選ぶ。
    pub fn subtree(&self, prefix: &str) -> Self {
        if prefix.is_empty() {
            return self.clone();
        }
        let prefix = format!("{}/", prefix.trim_end_matches('/'));
        Self(
            self.0
                .range(prefix.clone()..)
                .map_while(|(path, bytes)| {
                    path.strip_prefix(&prefix)
                        .map(|path| (path.to_owned(), bytes.clone()))
                })
                .collect(),
        )
    }

    /// 指定したファイル名を含むディレクトリを列挙する。ルートは空文字で表す。
    pub fn dirs_containing(&self, file: &str) -> Vec<String> {
        let mut dirs: Vec<_> = self
            .paths()
            .filter_map(|path| {
                let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
                (name == file).then(|| dir.to_owned())
            })
            .collect();
        dirs.sort_unstable();
        dirs
    }

    /// パスと内容が一致するかを比較するためのダイジェスト。
    pub fn digest(&self) -> String {
        skill_digest(self)
    }
}

/// パス順に各パスと内容を u64 のビッグエンディアン長で区切り、SHA-256 を小文字の16進数で返す。
pub fn skill_digest(files: &FileTree) -> String {
    let mut hash = Sha256::new();
    for (path, bytes) in &files.0 {
        hash.update((path.len() as u64).to_be_bytes());
        hash.update(path.as_bytes());
        hash.update((bytes.len() as u64).to_be_bytes());
        hash.update(bytes);
    }
    hex::encode(hash.finalize())
}

/// 読み取り時に除外した項目とその理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub path: String,
    pub reason: SkipReason,
}

/// 読み取り時に項目を除外する理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    Link,
    Special,
    NotUtf8,
    InvalidPath,
    TooLarge,
    TooDeep,
}

impl SkipReason {
    /// 除外理由を英語で返す。
    pub fn message(&self) -> &'static str {
        match self {
            Self::Link => "Link",
            Self::Special => "Special file",
            Self::InvalidPath => "Invalid relative path",
            Self::NotUtf8 => "Invalid UTF-8",
            Self::TooLarge => "File too large",
            Self::TooDeep => "Path too deep",
        }
    }
}
