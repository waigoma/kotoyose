"""Deterministic retained-cgroup stop evidence; no host controller or signals."""

from __future__ import annotations

import asyncio
import errno
import select
from types import SimpleNamespace
from unittest.mock import AsyncMock, Mock, call

import pytest

from harness import native_worker
from harness.native_worker import NativeLocalWorker


_UNIT = "ahs-native-retained-evidence.scope"
_CGROUP = "/user.slice/retained-evidence.scope"
_EVENTS_FD = 73
_TERM = ("kill", "--kill-whom=all", "--signal=TERM", _UNIT)
_SHOW = ("show", _UNIT, "-p", "ActiveState", "-p", "ControlGroup")
_TERM_FAILURES = [
    pytest.param((1, b"", b"Unit not loaded"), id="term-exit-1"),
    pytest.param(None, id="term-unavailable"),
]


@pytest.fixture(autouse=True)
def no_host_subprocesses(monkeypatch):
    monkeypatch.setattr(
        native_worker.asyncio,
        "create_subprocess_exec",
        AsyncMock(side_effect=AssertionError("This test must not launch a host process")),
    )


def _failed_term_case(monkeypatch, *, term, watch_result, events, show=None):
    """Use the real evidence helpers, with a single bounded systemd observation."""
    worker = NativeLocalWorker()
    watch = asyncio.get_running_loop().create_future()
    watch.set_result(watch_result)
    order = []

    async def control(*arguments):
        order.append(arguments)
        if arguments == _TERM:
            return term
        assert arguments == _SHOW, "TERM failure must not add or reorder stop signals"
        return show

    control_mock = AsyncMock(side_effect=control)
    monkeypatch.setattr(worker, "_control", control_mock)
    release = Mock(side_effect=AssertionError("TERM failure must not release the supervisor"))
    monkeypatch.setattr(worker, "_release_scope", release)

    async def finish(retained_watch, retained_fd, retained_group, **kwargs):
        order.append("finish_watch")
        assert retained_watch is watch
        assert retained_fd == _EVENTS_FD
        assert retained_group == _CGROUP
        return await NativeLocalWorker._finish_cgroup_watch(
            worker, retained_watch, retained_fd, retained_group, **kwargs
        )

    finish_mock = AsyncMock(side_effect=finish)
    monkeypatch.setattr(worker, "_finish_cgroup_watch", finish_mock)

    async def inactive(unit, *_args, **_kwargs):
        assert unit == _UNIT
        return "confirmed"

    inactive_mock = AsyncMock(side_effect=inactive)
    monkeypatch.setattr(worker, "_confirm_scope_inactive", inactive_mock, raising=False)
    pread = Mock(side_effect=events) if isinstance(events, OSError) else Mock(return_value=events)
    monkeypatch.setattr(native_worker.os, "pread", pread)
    path_fallback = AsyncMock(side_effect=AssertionError("Use the retained FD, not a reopened path"))
    monkeypatch.setattr(worker, "_confirm_cgroup_empty", path_fallback)
    return SimpleNamespace(
        worker=worker, watch=watch, order=order, control=control_mock, release=release,
        finish=finish_mock, inactive=inactive_mock, pread=pread, path_fallback=path_fallback,
    )


@pytest.mark.parametrize("term", _TERM_FAILURES)
@pytest.mark.parametrize("proof", ["watch", "populated-zero"])
async def test_failed_term_preserves_positive_retained_evidence(monkeypatch, term, proof):
    case = _failed_term_case(
        monkeypatch,
        term=term,
        watch_result=proof == "watch",
        events=OSError(errno.ENODEV, "removed cgroup") if proof == "watch" else b"populated 0\nfrozen 0\n",
    )

    result = await case.worker._stop_unit_with_events(_UNIT, 0, _CGROUP, _EVENTS_FD, case.watch)

    assert result == "confirmed"
    assert case.order == [_TERM, "finish_watch"]
    case.finish.assert_awaited_once()
    case.control.assert_awaited_once_with(*_TERM)
    case.inactive.assert_not_awaited()
    case.release.assert_not_called()
    case.path_fallback.assert_not_awaited()
    if proof == "watch":
        case.pread.assert_not_called()
    else:
        case.pread.assert_called_once_with(_EVENTS_FD, 4096, 0)


@pytest.mark.parametrize("term", _TERM_FAILURES)
async def test_failed_term_inactive_metadata_is_not_stop_proof(monkeypatch, term):
    case = _failed_term_case(
        monkeypatch,
        term=term,
        watch_result=False,
        events=OSError(errno.ENODEV, "removed cgroup"),
        show=(0, b"ActiveState=inactive\nControlGroup=\n", b""),
    )

    result = await case.worker._stop_unit_with_events(_UNIT, 0, _CGROUP, _EVENTS_FD, case.watch)

    assert result == "unconfirmed"
    assert case.order == [_TERM, "finish_watch"]
    case.finish.assert_awaited_once()
    case.inactive.assert_not_awaited()
    case.pread.assert_called_once_with(_EVENTS_FD, 4096, 0)
    case.release.assert_not_called()
    case.path_fallback.assert_not_awaited()


@pytest.mark.parametrize(
    "show",
    [
        pytest.param(None, id="all-control-unknown"),
        pytest.param((1, b"", b"Unit not found"), id="missing-unit"),
        pytest.param((1, b"ActiveState=inactive\nControlGroup=\n", b"failure"), id="failed-show-with-text"),
        pytest.param((0, b"", b""), id="empty-show"),
        pytest.param((0, b"LoadState=not-found\n", b""), id="not-found-text"),
        pytest.param((0,b"LoadState=not-found\nActiveState=inactive\nControlGroup=\n",b""),id="zero-exit-not-found-inactive-empty"),
        pytest.param((0, b"ActiveState=inactive\n", b""), id="missing-control-group"),
        pytest.param((0, b"ControlGroup=\n", b""), id="missing-active-state"),
        pytest.param((0, b"ActiveState=active\nControlGroup=\n", b""), id="active-scope"),
        pytest.param((0, b"ActiveState=failed\nControlGroup=\n", b""), id="failed-state"),
        pytest.param((0, b"ActiveState=inactive\nControlGroup=/still-present\n", b""), id="nonempty-control-group"),
    ],
)
@pytest.mark.parametrize("events", [b"populated 1\nfrozen 0\n", OSError(errno.ENODEV, "removed cgroup")])
async def test_failed_term_without_positive_evidence_stays_unconfirmed(monkeypatch, show, events):
    case = _failed_term_case(monkeypatch, term=None, watch_result=False, events=events, show=show)

    result = await case.worker._stop_unit_with_events(_UNIT, 0, _CGROUP, _EVENTS_FD, case.watch)

    assert result == "unconfirmed"
    assert case.order == [_TERM, "finish_watch"]
    case.finish.assert_awaited_once()
    case.inactive.assert_not_awaited()
    case.control.assert_awaited_once_with(*_TERM)
    assert case.control.await_count == 1
    case.pread.assert_called_once_with(_EVENTS_FD, 4096, 0)
    case.release.assert_not_called()
    case.path_fallback.assert_not_awaited()


@pytest.mark.parametrize("error_read", [0, 1], ids=["initial-read", "later-read"])
@pytest.mark.parametrize(
    "notifications,expected",
    [
        pytest.param([(_EVENTS_FD, select.POLLHUP)], True, id="retained-fd-hup"),
        pytest.param([(_EVENTS_FD, select.POLLERR | select.POLLHUP)], True, id="retained-fd-err-and-hup"),
        pytest.param([], False, id="no-event"),
        pytest.param([(_EVENTS_FD, select.POLLERR)], False, id="error-only"),
        pytest.param([(_EVENTS_FD, select.POLLIN | select.POLLPRI)], False, id="readiness-only"),
        pytest.param([(_EVENTS_FD, select.POLLNVAL)], False, id="invalid-fd"),
        pytest.param([(_EVENTS_FD, select.POLLNVAL | select.POLLHUP)], False, id="invalid-fd-with-hup"),
        pytest.param([(_EVENTS_FD + 1, select.POLLHUP)], False, id="other-fd-hup"),
    ],
)
def test_read_error_requires_actual_retained_fd_hup(monkeypatch, error_read, notifications, expected):
    pread = Mock(side_effect=[b"populated 1\n"] * error_read + [OSError(errno.ENODEV, "removed cgroup")])
    polls = [[(_EVENTS_FD, select.POLLPRI)]] * error_read + [notifications]
    poller = SimpleNamespace(register=Mock(), poll=Mock(side_effect=polls))
    close = Mock()
    monkeypatch.setattr(native_worker.os, "pread", pread)
    monkeypatch.setattr(native_worker.os, "close", close)
    monkeypatch.setattr(native_worker.select, "poll", Mock(return_value=poller))
    loop, started = Mock(), Mock()

    result = NativeLocalWorker._watch_cgroup_events_blocking(_EVENTS_FD, loop, started, wait_seconds=1)

    assert result is expected
    poller.register.assert_called_once_with(
        _EVENTS_FD, select.POLLPRI | select.POLLERR | select.POLLHUP
    )
    loop.call_soon_threadsafe.assert_called_once_with(started.set)
    assert pread.call_args_list == [call(_EVENTS_FD, 4096, 0)] * (error_read + 1)
    assert poller.poll.call_count == error_read + 1
    assert poller.poll.call_args == call(0), "Read failure may only inspect already-ready kernel evidence"
    assert all(0 <= args.args[0] <= 50 for args in poller.poll.call_args_list)
    close.assert_called_once_with(_EVENTS_FD)


def test_watch_populated_zero_remains_positive_without_polling(monkeypatch):
    pread = Mock(return_value=b"populated 0\nfrozen 0\n")
    poller = SimpleNamespace(register=Mock(), poll=Mock(side_effect=AssertionError("No poll needed")))
    close = Mock()
    monkeypatch.setattr(native_worker.os, "pread", pread)
    monkeypatch.setattr(native_worker.os, "close", close)
    monkeypatch.setattr(native_worker.select, "poll", Mock(return_value=poller))

    assert NativeLocalWorker._watch_cgroup_events_blocking(_EVENTS_FD, Mock(), None, wait_seconds=0) is True
    pread.assert_called_once_with(_EVENTS_FD, 4096, 0)
    poller.poll.assert_not_called()
    close.assert_called_once_with(_EVENTS_FD)


def test_watch_populated_scope_respects_zero_deadline(monkeypatch):
    pread = Mock(return_value=b"populated 1\nfrozen 0\n")
    poller = SimpleNamespace(register=Mock(), poll=Mock(side_effect=AssertionError("No wait after deadline")))
    close = Mock()
    monkeypatch.setattr(native_worker.os, "pread", pread)
    monkeypatch.setattr(native_worker.os, "close", close)
    monkeypatch.setattr(native_worker.select, "poll", Mock(return_value=poller))

    assert NativeLocalWorker._watch_cgroup_events_blocking(_EVENTS_FD, Mock(), None, wait_seconds=0) is False
    assert 1 <= pread.call_count <= 2
    poller.poll.assert_not_called()
    close.assert_called_once_with(_EVENTS_FD)


@pytest.mark.parametrize("live,code,mask,fd_offset,expected", [
    (True, errno.ENODEV, select.POLLPRI | select.POLLERR, 0, True),
    (False, errno.ENODEV, select.POLLPRI | select.POLLERR, 0, False),
    (True, errno.EIO, select.POLLPRI | select.POLLERR, 0, False),
    (True, errno.EBADF, select.POLLPRI | select.POLLERR, 0, False),
    (True, errno.ENOENT, select.POLLPRI | select.POLLERR, 0, False),
    (True, errno.ENODEV, select.POLLPRI, 0, False),
    (True, errno.ENODEV, select.POLLERR, 0, False),
    (True, errno.ENODEV, select.POLLIN, 0, False),
    (True, errno.ENODEV, select.POLLPRI | select.POLLERR | select.POLLNVAL, 0, False),
    (True, errno.ENODEV, select.POLLPRI | select.POLLERR, 1, False),
    (True, errno.ENODEV, 0, 0, False),
])
def test_deactivation_requires_live_retained_inode_and_exact_kernel_signals(
    monkeypatch, live, code, mask, fd_offset, expected,
):
    reads = ([b"populated 1\nfrozen 0\n"] if live else []) + [OSError(code, "fixture")]
    pread = Mock(side_effect=reads)
    notifications = [(_EVENTS_FD + fd_offset, mask)] if mask else []
    polls = ([[]] if live else []) + [notifications]
    poller = SimpleNamespace(register=Mock(), poll=Mock(side_effect=polls))
    close = Mock()
    monkeypatch.setattr(native_worker.os, "pread", pread)
    monkeypatch.setattr(native_worker.os, "close", close)
    monkeypatch.setattr(native_worker.select, "poll", Mock(return_value=poller))
    assert NativeLocalWorker._watch_cgroup_events_blocking(_EVENTS_FD, Mock(), None, 1) is expected
    poller.register.assert_called_once_with(_EVENTS_FD, select.POLLPRI | select.POLLERR | select.POLLHUP)
    close.assert_called_once_with(_EVENTS_FD)
