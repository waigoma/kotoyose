"""
管理 Web UI エンドポイント。

GET /admin/ui — 管理用 HTML ページを返す。
HTTP Basic 認証で保護 (user=HARNESS_BASIC_USER, pass=HARNESS_TOKEN)。
ブラウザがネイティブの認証ダイアログを表示し、以降の /admin/* API
リクエストにも自動的に Basic ヘッダを付与する。
"""

import hashlib
from pathlib import Path

from fastapi import APIRouter, Depends
from fastapi.responses import FileResponse, HTMLResponse

from ..auth import require_basic_auth

router = APIRouter(tags=["admin"], dependencies=[Depends(require_basic_auth)])

_STATIC_DIR = Path(__file__).resolve().parent.parent / "static" / "admin"
_INDEX_PATH = _STATIC_DIR / "index.html"
_CSS_PATH = _STATIC_DIR / "admin.css"
_JS_PATH = _STATIC_DIR / "admin.js"


def _asset_version() -> str:
    """静的アセットの内容からキャッシュ無効化用のハッシュを生成する。

    Returns:
        CSS / JS / HTML の内容に基づく 12 文字の SHA-256 ハッシュ。
    """
    digest = hashlib.sha256()
    for path in (_INDEX_PATH, _CSS_PATH, _JS_PATH):
        digest.update(path.read_bytes())
    return digest.hexdigest()[:12]


_ASSET_VERSION = _asset_version()
_ASSET_HEADERS = {
    "Cache-Control": "public, max-age=31536000, immutable",
}


@router.get("/admin/ui", response_class=HTMLResponse, include_in_schema=False)
async def admin_ui() -> HTMLResponse:
    """認証済みの管理 Web UI HTML を返す。

    Returns:
        外部 CSS / JS への内容ハッシュ付き参照を含む HTML レスポンス。
    """
    html = _INDEX_PATH.read_text(encoding="utf-8").replace(
        "__ASSET_VERSION__",
        _ASSET_VERSION,
    )
    return HTMLResponse(
        content=html,
        headers={"Cache-Control": "no-cache"},
    )


# StaticFiles を mount せず、既存 router の dependency chain を通る FileResponse
# にすることで、CSS / JS も /admin/ui と同じ Basic 認証境界に置く。
@router.get("/admin/ui/admin.css", include_in_schema=False)
async def admin_css() -> FileResponse:
    """認証済みの管理 Web UI CSS を返す。

    Returns:
        長期キャッシュ可能な CSS ファイルのレスポンス。
    """
    return FileResponse(
        _CSS_PATH,
        media_type="text/css",
        headers=_ASSET_HEADERS,
    )


@router.get("/admin/ui/admin.js", include_in_schema=False)
async def admin_js() -> FileResponse:
    """認証済みの管理 Web UI JavaScript を返す。

    Returns:
        長期キャッシュ可能な JavaScript ファイルのレスポンス。
    """
    return FileResponse(
        _JS_PATH,
        media_type="application/javascript",
        headers=_ASSET_HEADERS,
    )
