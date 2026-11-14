"""
管理 Web UI エンドポイント。

GET /admin/ui                       — 新しい管理 console (static/console) の HTML を返す。
GET /admin/legacy                   — 旧管理 UI (static/admin) の HTML を返す。内容は変えない。
GET /admin/ui/admin.css|admin.js    — 旧 UI の内容ハッシュ付きアセット (旧 HTML が参照する)。
GET /admin/ui/console/{hash}/{path} — console のアセット。hash が現在の内容と一致するときだけ返す。

すべて HTTP Basic 認証で保護 (user=HARNESS_BASIC_USER, pass=HARNESS_TOKEN)。
ブラウザがネイティブの認証ダイアログを表示し、以降の /admin/* API
リクエストにも自動的に Basic ヘッダを付与する。
"""

import hashlib
from pathlib import Path

from fastapi import APIRouter, Depends, HTTPException
from fastapi.responses import FileResponse, HTMLResponse

from ..auth import require_basic_auth

router = APIRouter(tags=["admin"], dependencies=[Depends(require_basic_auth)])

_STATIC_ROOT = Path(__file__).resolve().parent.parent / "static"
_LEGACY_DIR = _STATIC_ROOT / "admin"
_LEGACY_INDEX_PATH = _LEGACY_DIR / "index.html"
_CSS_PATH = _LEGACY_DIR / "admin.css"
_JS_PATH = _LEGACY_DIR / "admin.js"

_CONSOLE_DIR = _STATIC_ROOT / "console"
_CONSOLE_INDEX_PATH = _CONSOLE_DIR / "index.html"


def _asset_version() -> str:
    """旧 UI の静的アセットの内容からキャッシュ無効化用のハッシュを生成する。

    Returns:
        CSS / JS / HTML の内容に基づく 12 文字の SHA-256 ハッシュ。
    """
    digest = hashlib.sha256()
    for path in (_LEGACY_INDEX_PATH, _CSS_PATH, _JS_PATH):
        digest.update(path.read_bytes())
    return digest.hexdigest()[:12]


def _console_files() -> list[Path]:
    """console のフォルダ内のファイル (順序固定)。"""
    return sorted(path for path in _CONSOLE_DIR.rglob("*") if path.is_file())


def _console_version() -> str:
    """console の全ファイルの相対パスと内容から、URL 用のハッシュを作る。

    どれか 1 つでも変わると、アセットの URL が変わって古いキャッシュを使わない。
    """
    digest = hashlib.sha256()
    for path in _console_files():
        digest.update(path.relative_to(_CONSOLE_DIR).as_posix().encode("utf-8"))
        digest.update(path.read_bytes())
    return digest.hexdigest()[:12]


_ASSET_VERSION = _asset_version()
_CONSOLE_VERSION = _console_version()
_CONSOLE_BASE = f"/admin/ui/console/{_CONSOLE_VERSION}"
_ASSET_HEADERS = {
    "Cache-Control": "public, max-age=31536000, immutable",
}


def _legacy_html() -> str:
    return _LEGACY_INDEX_PATH.read_text(encoding="utf-8").replace(
        "__ASSET_VERSION__",
        _ASSET_VERSION,
    )


@router.get("/admin/ui", response_class=HTMLResponse, include_in_schema=False)
async def admin_ui() -> HTMLResponse:
    """認証済みの管理 console の HTML を返す。

    Returns:
        内容ハッシュ付き URL のアセットを参照する HTML レスポンス。
    """
    html = _CONSOLE_INDEX_PATH.read_text(encoding="utf-8").replace("__ASSET_BASE__", _CONSOLE_BASE)
    return HTMLResponse(
        content=html,
        headers={"Cache-Control": "no-cache"},
    )


@router.get("/admin/legacy", response_class=HTMLResponse, include_in_schema=False)
async def admin_legacy() -> HTMLResponse:
    """認証済みの旧管理 UI の HTML を返す (内容は移動前と同じ)。

    Returns:
        外部 CSS / JS への内容ハッシュ付き参照を含む HTML レスポンス。
    """
    return HTMLResponse(
        content=_legacy_html(),
        headers={"Cache-Control": "no-cache"},
    )


# StaticFiles を mount せず、既存 router の dependency chain を通る FileResponse
# にすることで、CSS / JS も /admin/ui と同じ Basic 認証境界に置く。
@router.get("/admin/ui/admin.css", include_in_schema=False)
async def admin_css() -> FileResponse:
    """認証済みの旧管理 UI CSS を返す。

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
    """認証済みの旧管理 UI JavaScript を返す。

    Returns:
        長期キャッシュ可能な JavaScript ファイルのレスポンス。
    """
    return FileResponse(
        _JS_PATH,
        media_type="application/javascript",
        headers=_ASSET_HEADERS,
    )


@router.get("/admin/ui/console/{version}/{path:path}", include_in_schema=False)
async def console_asset(version: str, path: str) -> FileResponse:
    """console のアセットを返す。版が現在の内容のハッシュと違えば 404。

    index.html は HTML として /admin/ui から返すので、ここでは配らない。

    Args:
        version: URL に埋め込まれた console の内容ハッシュ。
        path: console フォルダ内の相対パス。

    Returns:
        長期キャッシュ可能なアセットのレスポンス。
    """
    if version != _CONSOLE_VERSION:
        raise HTTPException(status_code=404, detail="asset version not found")
    target = (_CONSOLE_DIR / path).resolve()
    if (
        not target.is_relative_to(_CONSOLE_DIR)
        or not target.is_file()
        or target == _CONSOLE_INDEX_PATH
    ):
        raise HTTPException(status_code=404, detail="asset not found")
    return FileResponse(target, headers=_ASSET_HEADERS)
