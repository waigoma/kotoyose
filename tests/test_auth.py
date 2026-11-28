"""管理 API の認証境界を HTTP 経由で確認する。"""

import pytest
from fastapi.testclient import TestClient

from kotoyose import auth
from kotoyose.app import app


@pytest.mark.parametrize("path", ["/admin/session", "/admin/sessions"])
def test_admin_routes_accept_basic_credentials(monkeypatch, path):
    monkeypatch.setattr(auth, "API_KEY", "secret-token")
    monkeypatch.setattr(auth, "BASIC_AUTH_USER", "kotoyose-service")
    response = TestClient(app).get(path, auth=("kotoyose-service", "secret-token"))
    assert response.status_code == 200


@pytest.mark.parametrize("path", ["/admin/session", "/admin/sessions"])
@pytest.mark.parametrize("headers", [{}, {"Authorization": "Bearer secret-token"}])
def test_admin_routes_require_admin_authentication(monkeypatch, path, headers):
    monkeypatch.setattr(auth, "API_KEY", "secret-token")
    response = TestClient(app).get(path, headers=headers)
    assert response.status_code == 401
    assert response.headers["WWW-Authenticate"] == 'Basic realm="kotoyose-admin"'
