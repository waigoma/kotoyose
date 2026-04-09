# Secretary Service (最小版)

Claude Agent SDK を OpenAI 互換 API でラップしたもの。
Open WebUI などの OpenAI 互換クライアントから叩ける。

## 前提

- Python 3.11 以上
- `claude` CLI が同じマシンに入っていて、Max サブスクにログイン済みであること
  (SDK は CLI の認証情報をそのまま使うので API キーは不要)

## セットアップ

```bash
# 1. venv を作る
python3 -m venv .venv
source .venv/bin/activate

# 2. 依存をインストール
pip install -e .

# 3. 環境変数を設定 (作業ディレクトリの指定だけ)
cp .env.example .env
# .env を編集して SECRETARY_CWD を自分の環境に合わせる
set -a; source .env; set +a

# 4. 作業ディレクトリを作る (まだ無ければ)
mkdir -p "$SECRETARY_CWD"
```

## 起動

```bash
uvicorn secretary.main:app --host 0.0.0.0 --port 8000 --reload
```

## 動作確認

```bash
# 生存確認
curl http://localhost:8000/health

# モデル一覧
curl http://localhost:8000/v1/models

# チャット
curl http://localhost:8000/v1/chat/completions \
  -H "Content-Type: application/json" \
  -d '{
    "model": "secretary-chat",
    "messages": [{"role": "user", "content": "自己紹介してください"}]
  }'
```

## Open WebUI から使う

Open WebUI の設定画面で:

- Settings → Connections → OpenAI API
- Base URL: `http://<このマシンのIP>:8000/v1`
- API Key: `dummy` (任意の文字列でOK)

保存するとモデル選択に `secretary-chat` / `secretary-journal` / `secretary-news` が出てくる。

## 現状の制限

- ストリーミング非対応 (`stream: false` のみ)
- セッションはメモリ上 → 再起動すると全部消える
- model 名ごとに会話が1本だけ → 「新しい会話」を始めるには別の model 名を使うかサービス再起動
- 認証なし → Tailscale など外部到達不可な内側で動かす前提
