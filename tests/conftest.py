"""試験全体の共通設定。"""

import pytest
import structlog


@pytest.fixture(autouse=True)
def _structlog_without_logger_cache(monkeypatch):
    """lifespan に入る試験が structlog の logger を固定しないようにする。

    本番の configure_logging は cache_logger_on_first_use=True。試験で lifespan に
    入るとその後に初めて使われた module の logger が JSON 出力のまま固定され、後続の
    capture_logs を使う試験が何も捕まえられなくなる (試験の順番で落ちる)。本番の
    設定はそのまま使い、cache だけ切る。
    """
    import harness.app as app_module

    original = app_module.configure_logging

    def configure_without_cache():
        original()
        structlog.configure(cache_logger_on_first_use=False)

    monkeypatch.setattr(app_module, "configure_logging", configure_without_cache)
