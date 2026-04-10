"""
config.yml の読み込みと ClaudeAgentOptions 生成テスト。
"""
import os
import textwrap
from unittest.mock import patch

import pytest

from secretary.config import _load_yaml_config, build_options, ModelPreset, SecretaryConfig


def test_defaults_when_no_config(tmp_path):
    """YAML ファイルがない場合はデフォルト preset が使われる。"""
    with patch.dict(os.environ, {"SECRETARY_CONFIG": str(tmp_path / "nonexistent.yml")}):
        config = _load_yaml_config()
    # setting_sources のデフォルトは None (CLAUDE.md auto-discovery 無効)
    assert config.defaults.setting_sources is None
    assert config.defaults.deny == []
    assert config.defaults.system_prompt_files == []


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


def test_setting_sources_none_disables_claude_md(tmp_path):
    """setting_sources を省略すると None になり、CLAUDE.md auto-discovery が無効になる。"""
    yaml_file = tmp_path / "config.yml"
    yaml_file.write_text("defaults:\n  cwd: ~/secretary-workspace\n")
    with patch.dict(os.environ, {"SECRETARY_CONFIG": str(yaml_file)}):
        config = _load_yaml_config()
    with patch("secretary.config._config", config):
        opts = build_options("any-model")
    assert opts.setting_sources is None


def test_system_prompt_files_appended(tmp_path):
    """system_prompt_files のファイル内容が system_prompt.append に結合される。"""
    md_file = tmp_path / "custom.md"
    md_file.write_text("# Custom Instructions\nRespond in English.")

    yaml_content = textwrap.dedent(f"""
        models:
          test-model:
            system_prompt_files:
              - "{md_file}"
    """)
    yaml_file = tmp_path / "config.yml"
    yaml_file.write_text(yaml_content)
    with patch.dict(os.environ, {"SECRETARY_CONFIG": str(yaml_file)}):
        config = _load_yaml_config()
    with patch("secretary.config._config", config):
        opts = build_options("test-model")

    assert opts.system_prompt is not None
    assert opts.system_prompt["type"] == "preset"
    assert opts.system_prompt["preset"] == "claude_code"
    assert "Custom Instructions" in opts.system_prompt.get("append", "")


def test_system_prompt_preset_always_set(tmp_path):
    """system_prompt_files が空でも SystemPromptPreset が設定される。"""
    with patch.dict(os.environ, {"SECRETARY_CONFIG": str(tmp_path / "none.yml")}):
        config = _load_yaml_config()
    with patch("secretary.config._config", config):
        opts = build_options("any-model")
    assert opts.system_prompt == {"type": "preset", "preset": "claude_code"}


def test_system_prompt_files_missing_file_skipped(tmp_path):
    """存在しないファイルはスキップされる。"""
    yaml_content = textwrap.dedent("""
        models:
          test-model:
            system_prompt_files:
              - "/nonexistent/path/file.md"
    """)
    yaml_file = tmp_path / "config.yml"
    yaml_file.write_text(yaml_content)
    with patch.dict(os.environ, {"SECRETARY_CONFIG": str(yaml_file)}):
        config = _load_yaml_config()
    with patch("secretary.config._config", config):
        opts = build_options("test-model")
    # append キーなし (空ファイルリスト = スキップ)
    assert "append" not in opts.system_prompt
