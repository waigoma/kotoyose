from types import SimpleNamespace
from pathlib import Path

import pytest

from harness.config import HarnessConfig, ModelPreset
from harness.model_discovery import _cursor_model_details
from harness.runtime.cursor import CursorRuntimeSession, _cursor_model_params, build_cursor_session
from harness.runtime.translation import translate_runtime_config


def test_cursor_model_params_normalizes_yaml_scalars():
    assert _cursor_model_params({"fast": True, "effort": "xhigh", "budget": 3}) == {
        "fast": "true",
        "effort": "xhigh",
        "budget": "3",
    }


@pytest.mark.parametrize("value", [[], {"nested": {"x": 1}}, {"none": None}])
def test_cursor_model_params_rejects_non_scalar_values(value):
    if isinstance(value, list):
        with pytest.raises(ValueError, match="object"):
            _cursor_model_params(value)
    else:
        with pytest.raises(ValueError, match="string / number / boolean"):
            _cursor_model_params(value)


def test_cursor_builder_maps_common_effort_and_provider_params(tmp_path, monkeypatch):
    monkeypatch.setattr("harness.config._config", HarnessConfig())
    session = build_cursor_session(
        ModelPreset(
            provider="cursor",
            model="grok-4.6",
            cwd=str(tmp_path),
            effort="xhigh",
            cursor={"model_params": {"fast": True}},
        ),
        None,
        None,
    )
    assert session.model_params == {"fast": "true", "effort": "xhigh"}


def test_cursor_provider_specific_effort_wins_over_common_effort(tmp_path, monkeypatch):
    monkeypatch.setattr("harness.config._config", HarnessConfig())
    session = build_cursor_session(
        ModelPreset(
            provider="cursor",
            model="grok-4.6",
            cwd=str(tmp_path),
            effort="xhigh",
            cursor={"model_params": {"effort": "medium"}},
        ),
        None,
        None,
    )
    assert session.model_params["effort"] == "medium"


def test_cursor_effort_is_no_longer_reported_unsupported():
    translated = translate_runtime_config(
        HarnessConfig(), ModelPreset(provider="cursor", effort="xhigh")
    )
    assert "effort" not in translated.unsupported_fields


@pytest.mark.asyncio
async def test_cursor_agent_options_receive_model_params(monkeypatch):
    captured = {}

    class FakeClient:
        async def aclose(self):
            pass

    class FakeAgent:
        agent_id = "agent"

    async def launch_bridge(**kwargs):
        return FakeClient()

    async def create(options, *, client, api_key=None):
        captured["options"] = options
        return FakeAgent()

    monkeypatch.setenv("CURSOR_API_KEY", "test")
    monkeypatch.setattr("harness.runtime.cursor.AsyncClient.launch_bridge", launch_bridge)
    monkeypatch.setattr("harness.runtime.cursor.AsyncAgent.create", create)
    await CursorRuntimeSession(
        "grok-4.6",
        "/tmp",
        model_params={"effort": "xhigh", "fast": "true"},
    )._ensure_agent()

    model = captured["options"].model
    assert model["id"] == "grok-4.6"
    assert {(item["id"], item["value"]) for item in model["params"]} == {
        ("effort", "xhigh"),
        ("fast", "true"),
    }


def test_cursor_model_details_preserve_parameters_and_variants():
    values = [SimpleNamespace(value="low", display_name="Low"), SimpleNamespace(value="high", display_name="High")]
    parameter = SimpleNamespace(id="effort", display_name="Effort", values=values)
    variant = SimpleNamespace(
        display_name="Fast High",
        description="fast variant",
        is_default=True,
        params=[SimpleNamespace(id="fast", value="true"), SimpleNamespace(id="effort", value="high")],
    )
    model = SimpleNamespace(
        id="grok-4.6",
        display_name="Cursor Grok 4.6",
        description="model",
        parameters=[parameter],
        variants=[variant],
    )
    detail = _cursor_model_details([model])[0]
    assert detail["parameters"][0]["id"] == "effort"
    assert detail["parameters"][0]["values"][1]["value"] == "high"
    assert detail["variants"][0]["params"][0] == {"id": "fast", "value": "true"}


def test_admin_ui_and_example_expose_cursor_model_params():
    root = Path(__file__).resolve().parents[1]
    js = (root / "src/harness/static/admin/admin.js").read_text()
    example = (root / "config.example.yml").read_text()
    assert "CURSOR MODEL PARAMETERS" in js
    assert "model_details" in js
    assert "cursorModelParamsState" in js
    assert "model_params: {}" in example
    assert "prompt_file_refs: [taskhub-coding-gates, taskhub-coding-git]" in example
