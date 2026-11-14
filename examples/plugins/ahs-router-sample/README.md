# ahs-router-sample

`round_robin` という pool policy を足す、AHS plugin の最小例 (contract `ahs.plugin/1`)。

## 入れ方

1. AHS の venv に入れる (AHS 本体は編集しない)。

   ```sh
   cd /path/to/agent-harness-server
   uv pip install -e /path/to/examples/plugins/ahs-router-sample
   ```

2. manifest の digest を計算する。

   ```sh
   uv run python -c "from harness.plugins import manifest_digest; from ahs_router_sample import manifest; print(manifest_digest(manifest()))"
   ```

3. `execution.json` に grant を書く。載っていない plugin は、入れてあっても読み込まれない。

   ```json
   "plugins": {
     "ahs-router-sample": {
       "version": "0.1.0",
       "manifest_digest": "<2 の出力>",
       "grant": {"places": [], "max_surface": "none", "routers": ["round_robin"]}
     }
   }
   ```

4. AHS を再起動する (読み込みは起動時だけ)。`GET /v1/capabilities/extensions` に router が `plugin: ahs-router-sample` で出る。
   `config.yml` の pool の `policy: round_robin` で使える。

version か manifest が変わると digest が合わず、読み込まれずに警告 (`plugin.skipped`) が残る。
宣言が広がる更新は、owner が digest を書き直すまで効かない。
