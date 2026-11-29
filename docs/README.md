# Kotoyose v2.0.0 の文書

Host と Child は単一 Cargo workspace の Pure Rust 実装です。
Python ランタイムと OpenSSL は不要で、TLS は `rustls` を使います。

- [クイックスタートと構成](../README.md)
- [利用ガイド](usage-guide.md): Config v2、Console、quota、Child、安全性、検証。
- [provider の追加](adding-a-provider.md): Rust 実装と provider 宣言。
- [ロードマップ](ROADMAP.md): v2.0.0 の到達点と提供範囲。
- [変更履歴](../CHANGELOG.md)
- [Security policy](../SECURITY.md)

## 旧契約の参考資料

v2 の提供状況は各文書の冒頭を確認してください。

- [ACP エージェント](acp-agent.md)
- [実行 API v1](hub-execution-v1.md)
- [エージェント開発標準 v1](standards/agent-development-standard-v1.md)
- [適合チェックリスト](standards/conformance-v1.md)
