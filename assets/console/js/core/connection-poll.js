// 確認中の接続がある間だけ、キャッシュ版の接続一覧を読み直す。

import { api } from "./api.js";

export const CHECK_INTERVAL_MS = 1000;
const MAX_FAILURES = 5;

export function anyChecking(connections) {
  return (connections || []).some((conn) => conn?.state?.checking === true);
}

/**
 * `apply(response)` で画面を更新する。描画を後回しにした場合は false を返すと読み直す。
 * `watch` は表示済みの一覧から、`update` は新しい応答を反映してから監視を続ける。
 * `root` が画面から外れると止まる。画面遷移では `teardown` を呼ぶ。
 */
export function connectionPoller(root, { apply, onError = () => {} }) {
  let timer = null;
  let disposed = false;
  let revision = 0;
  let failures = 0;
  const alive = () => !disposed && root.isConnected;
  // revision を進めて、実行中の読み取り結果も無効にする。
  const pause = () => {
    revision++;
    clearTimeout(timer);
    timer = null;
  };

  function schedule() {
    const current = revision;
    timer = setTimeout(async () => {
      timer = null;
      if (!alive() || current !== revision) return;
      let response;
      try {
        response = await api.connections({ cached: true });
      } catch (error) {
        if (!alive() || current !== revision) return;
        if (++failures < MAX_FAILURES) schedule();
        else onError(error);
        return;
      }
      if (alive() && current === revision) update(response);
    }, CHECK_INTERVAL_MS);
  }

  function update(response) {
    pause();
    failures = 0;
    if (!alive()) return;
    if (apply(response) === false || anyChecking(response?.connections)) schedule();
  }

  function watch(connections) {
    pause();
    failures = 0;
    if (alive() && anyChecking(connections)) schedule();
  }

  return { update, watch, pause, teardown: () => { disposed = true; pause(); } };
}
