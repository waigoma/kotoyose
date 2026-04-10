"""
secretary-config.yml の読み込みと ClaudeAgentOptions 生成テスト。
"""
import os
import textwrap
from unittest.mock import patch

import pytest

from secretary.config import _load_yaml_config, build_options, ModelPreset, SecretaryConfig


def test_defaults_when_no_config(tmp_path):
    """YAML ファイルがない場合はデフォルト preset が使われる。"""
    # Point to a non-existent file
    with patch.dict(os.environ, {"SECRETARY_CONFIG": str(tmp_path / "nonexistent.yml")}):
        config = _load_yaml_config()
    assert config.defaults.setting_sources == ["project"]
    assert config.defaults.deny == []


def test_model_preset_override(tmp_path):
    """models.secretary-chat が定義されていれば使われる。"""
    yaml_content = textwrap.dedent("""
        models:
          secretary-chat:
            setting_sources: [user, project]
            deny:
              - "Bash(rm -rf*)"
    """)
    yaml_file = tmp_path / "config.yml"
    yaml_file.write_text(yaml_content)
    with patch.dict(os.environ, {"SECRETARY_CONFIG": str(yaml_file)}):
        config = _load_yaml_config()
    preset = config.preset_for("secretary-chat")
    assert preset.setting_sources == ["user", "project"]
    assert "Bash(rm -rf*)" in preset.deny


def test_unknown_model_falls_back_to_defaults(tmp_path):
    """未知モデルは defaults が使われる。"""
    yaml_content = textwrap.dedent("""
        defaults:
          setting_sources: [project]
          deny: ["Bash(curl*)"]
    """)
    yaml_file = tmp_path / "config.yml"
    yaml_file.write_text(yaml_content)
    with patch.dict(os.environ, {"SECRETARY_CONFIG": str(yaml_file)}):
        config = _load_yaml_config()
    preset = config.preset_for("unknown-model")
    assert preset.setting_sources == ["project"]
    assert "Bash(curl*)" in preset.deny


def test_cwd_tilde_expanded(tmp_path):
    """cwd の ~ が展開される。"""
    yaml_content = textwrap.dedent("""
        defaults:
          cwd: "~/my-workspace"
    """)
    yaml_file = tmp_path / "config.yml"
    yaml_file.write_text(yaml_content)
    with patch.dict(os.environ, {"SECRETARY_CONFIG": str(yaml_file)}):
        config = _load_yaml_config()
    assert not config.defaults.cwd.startswith("~")
    assert config.defaults.cwd.startswith("/")


def test_deny_list_passed_to_disallowed_tools(tmp_path):
    """deny リストが ClaudeAgentOptions.disallowed_tools に渡される。"""
    yaml_content = textwrap.dedent("""
        models:
          test-model:
            deny:
              - "Bash(rm -rf*)"
              - "Write(/etc/*)"
    """)
    yaml_file = tmp_path / "config.yml"
    yaml_file.write_text(yaml_content)
    with patch.dict(os.environ, {"SECRETARY_CONFIG": str(yaml_file)}):
        config = _load_yaml_config()
    with patch("secretary.config._config", config):
        opts = build_options("test-model")
    assert opts.disallowed_tools == ["Bash(rm -rf*)", "Write(/etc/*)"]


def test_permission_mode_always_bypass(tmp_path):
    """permission_mode は常に bypassPermissions。"""
    yaml_file = tmp_path / "config.yml"
    yaml_file.write_text("defaults:\n  setting_sources: [project]\n")
    with patch.dict(os.environ, {"SECRETARY_CONFIG": str(yaml_file)}):
        config = _load_yaml_config()
    with patch("secretary.config._config", config):
        opts = build_options("any-model")
    assert opts.permission_mode == "bypassPermissions"


def test_setting_sources_configurable(tmp_path):
    """setting_sources が YAML から設定される。"""
    yaml_content = textwrap.dedent("""
        models:
          secretary-dev:
            setting_sources: [user, project]
    """)
    yaml_file = tmp_path / "config.yml"
    yaml_file.write_text(yaml_content)
    with patch.dict(os.environ, {"SECRETARY_CONFIG": str(yaml_file)}):
        config = _load_yaml_config()
    with patch("secretary.config._config", config):
        opts = build_options("secretary-dev")
    assert opts.setting_sources == ["user", "project"]
