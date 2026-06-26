---
name: hello-harness
description: harness の skills 配線が効いているか確認するための最小サンプル skill。動作確認以外の用途はない。
---

# hello-harness

これは agent-harness-server の skills 配線確認用サンプルですわ。

このスキルが呼び出せたら、`plugins` (--plugin-dir) 経由の skill 読み込みと
`skills` 名前フィルタが `bare: true` のまま機能していることの証左になります。

呼び出されたら「hello from harness skill bundle」とだけ返してください。
