"""会話キー導出ロジックのユニットテスト。"""

from secretary.conversation_key import derive_conversation_key
from secretary.models import ChatMessage


def _msgs(*pairs):
    """(role, content) のタプルリストから ChatMessage リストを作る。"""
    return [ChatMessage(role=r, content=c) for r, c in pairs]


def test_header_takes_priority():
    """X-Conversation-Key ヘッダが設定されていれば、それをそのまま返す。"""
    msgs = _msgs(("user", "Hello"))
    key = derive_conversation_key(
        header_key="discord:channel:9876",
        messages=msgs,
    )
    assert key == "discord:channel:9876"


def test_webui_fallback_uses_first_message():
    """ヘッダなし → 最初のメッセージ内容の SHA-256 から webui: キーを作る。"""
    msgs = _msgs(("user", "今日のタスクを整理して"))
    key = derive_conversation_key(header_key=None, messages=msgs)
    assert key.startswith("webui:")
    # 同じメッセージ → 同じキー
    key2 = derive_conversation_key(header_key=None, messages=msgs)
    assert key == key2


def test_webui_different_first_message_gives_different_key():
    """最初のメッセージが違えば異なるキーになる。"""
    msgs_a = _msgs(("user", "タスクA"))
    msgs_b = _msgs(("user", "タスクB"))
    key_a = derive_conversation_key(header_key=None, messages=msgs_a)
    key_b = derive_conversation_key(header_key=None, messages=msgs_b)
    assert key_a != key_b


def test_webui_key_stable_across_conversation_growth():
    """会話が伸びても最初のメッセージが同じならキーは変わらない。"""
    msgs_first = _msgs(("user", "最初のメッセージ"))
    msgs_later = _msgs(
        ("user", "最初のメッセージ"),
        ("assistant", "はい"),
        ("user", "続きを"),
    )
    key1 = derive_conversation_key(header_key=None, messages=msgs_first)
    key2 = derive_conversation_key(header_key=None, messages=msgs_later)
    assert key1 == key2


def test_no_messages_and_no_header_returns_stateless():
    """メッセージなし・ヘッダなし → stateless キーを返す。"""
    key = derive_conversation_key(header_key=None, messages=[])
    assert key == "stateless"
