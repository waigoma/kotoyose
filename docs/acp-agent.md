# ACP エージェントの提供状況

v1 の `kotoyose-acp` は ACP クライアントから alias を呼ぶコマンドでした。
v2.0.0 の Cargo workspace は、このクライアント向けコマンドを提供していません。
旧仮想環境を指定する導入手順は使用しないでください。

v2 の `acp` driver は Host / Child から ACP 対応 provider CLI を実行する機能です。
クライアント向け ACP エージェントとは役割が異なります。
[Rust ACP driver](../crates/kotoyose-runtime/src/drivers/acp.rs) を参照してください。

現行のクライアント接続には `/v1/models` と `/v1/chat/completions` を使います。
Client API key と alias の設定は [利用ガイド](usage-guide.md) を参照してください。
