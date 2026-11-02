import copy
import json
from pathlib import Path

import pytest
from pydantic import TypeAdapter, ValidationError

from harness.hub_execution_contract import (
    HubExecutionAck, HubExecutionAction, HubExecutionAllow, HubExecutionCancel,
    HubExecutionClosed, HubExecutionCreate, HubExecutionDeny, HubExecutionError,
    HubExecutionReceipt, HubExecutionSnapshot, HubErrorEnvelope, HubTerminal, validate_create,
)
from harness.hub_execution_digest import hub_canonical_json, hub_digest, hub_request_digest, hub_work_digest, read_hub_json

FIXTURE = json.loads((Path(__file__).parent / 'fixtures/hub_execution_v1.json').read_text())
MODELS = {'acks': HubExecutionAck, 'snapshots': HubExecutionSnapshot, 'allows': HubExecutionAllow,
          'denies': HubExecutionDeny, 'receipts': HubExecutionReceipt, 'actions': HubExecutionAction,
          'cancels': HubExecutionCancel, 'closed': HubExecutionClosed, 'errors': HubErrorEnvelope}


def test_fixture_vectors_parse_strictly():
    for section, model in MODELS.items():
        for value in FIXTURE[section]:
            assert model.model_validate(value).model_dump(mode='json') == value
    for vector in FIXTURE['creates']:
        value = vector['value']
        assert HubExecutionCreate.model_validate(value).model_dump(mode='json') == value
        for mutate in (
            lambda v: v.update(unknown=1),
            lambda v: v['execution']['work']['requirements']['worker_requirements'].update(unknown=1),
            lambda v: v['execution']['work'].pop('role'),
            lambda v: v['execution'].update(schema_version='unknown'),
            lambda v: v['execution']['work'].update(work_kind='unknown'),
            lambda v: v['execution']['time'].update(run_hard_ms=2**53),
            lambda v: v['execution']['recovery'].update(fault_retries_used=True),
            lambda v: v['execution']['money'].update(allocation_units='1.1234567890123'),
            lambda v: v['execution']['initial_authorization'].update(issued_at='2026-01-01T00:00:00+01:00'),
        ):
            bad = copy.deepcopy(value)
            mutate(bad)
            with pytest.raises(ValidationError):
                HubExecutionCreate.model_validate(bad)
    with pytest.raises(HubExecutionError):
        read_hub_json(b'{"x":"\\ud800"}')


def test_digests_match_fixture():
    for vector in FIXTURE['creates']:
        assert hub_work_digest(vector['value']) == vector['work_digest']
        assert hub_request_digest(vector['value']) == vector['request_digest']
    raw = copy.deepcopy(FIXTURE['creates'][0]['value'])
    original = (hub_work_digest(raw), hub_request_digest(raw))
    raw['execution']['initial_authorization']['charge']['reservation_ref'] = 'changed'
    assert hub_work_digest(raw) == original[0]
    assert hub_request_digest(raw) != original[1]
    raw['execution']['predecessor'] = {'idempotency_key': 'previous', 'execution_id': 'previous', 'relation': 'rerun'}
    assert hub_work_digest(raw) != original[0]


def test_canonical_vectors_match():
    for vector in FIXTURE['canonical']:
        assert hub_canonical_json(vector['value']) == vector['canonical']
        assert hub_digest(vector['value']) == vector['digest']
    assert hub_canonical_json({'10': 0, '2': 0, '01': 0, '0': 0, '4294967294': 0, '4294967295': 0, '00': 0}) == (
        '{"0":0,"2":0,"10":0,"4294967294":0,"00":0,"01":0,"4294967295":0}'
    )


def test_additional_contract_rules():
    raw = copy.deepcopy(FIXTURE['creates'][0]['value'])
    for model, profile in [(None, None), ('model', 'profile')]:
        body = copy.deepcopy(raw)
        body['execution']['work'].update(model=model, runtime_profile=profile)
        body['execution']['work_digest'] = hub_work_digest(body)
        body['execution']['initial_authorization']['work_digest'] = body['execution']['work_digest']
        with pytest.raises(HubExecutionError):
            validate_create(HubExecutionCreate.model_validate(body), body)
    body = copy.deepcopy(raw)
    body['execution']['idempotency_key'] = 'a/b'
    with pytest.raises(ValidationError):
        HubExecutionCreate.model_validate(body)
    terminal = {'kind': 'resume_unavailable', 'cause': 'predecessor_mismatch', 'handoff_refs': [],
                'workspace_ref': 'workspace:1', 'work_digest': '0' * 64}
    assert TypeAdapter(HubTerminal).validate_python(terminal).cause == 'predecessor_mismatch'


def test_authorization_bounds_and_shape():
    from datetime import timedelta
    from harness.hub_execution_contract import validate_allow_bounds
    from harness.hub_execution_digest import hub_utc, parse_hub_utc

    raw = copy.deepcopy(FIXTURE['creates'][0]['value'])
    create = HubExecutionCreate.model_validate(raw)
    allow = create.execution.initial_authorization
    validate_allow_bounds(create, allow)
    issued = parse_hub_utc(allow.issued_at)
    for change in (
        {'expires_at': hub_utc(issued + timedelta(milliseconds=60001))},
        {'not_before': allow.expires_at},
        {'allowed_active_ms': create.execution.time.run_hard_ms + 1},
        {'authority_ceiling_at': hub_utc(issued + timedelta(seconds=60))},
        {'charge': None},
    ):
        with pytest.raises(HubExecutionError):
            validate_allow_bounds(create, allow.model_copy(update=change))
    body = copy.deepcopy(raw)
    body['execution']['authority_ceilings'] = [{'kind': 'approval', 'evidence_ref': 'evidence',
                                                'expires_at': hub_utc(issued + timedelta(seconds=65))}]
    body['execution']['initial_authorization']['authority_ceiling_at'] = hub_utc(issued + timedelta(seconds=65))
    body['execution']['initial_authorization']['expires_at'] = hub_utc(issued + timedelta(seconds=60))
    updated = HubExecutionCreate.model_validate(body)
    validate_allow_bounds(updated, updated.execution.initial_authorization)
    for ceiling in [None, hub_utc(issued + timedelta(seconds=66)), hub_utc(issued + timedelta(seconds=60))]:
        with pytest.raises(HubExecutionError):
            validate_allow_bounds(updated, updated.execution.initial_authorization.model_copy(update={'authority_ceiling_at': ceiling}))
    for invalid in [b'{"n":1.0}', b'{"n":NaN}', b'[]', b'{"n":9007199254740992}']:
        with pytest.raises(HubExecutionError):
            read_hub_json(invalid)


def test_g17_values_are_rejected():
    raw = copy.deepcopy(FIXTURE['creates'][0]['value'])
    body = copy.deepcopy(raw)
    body['execution']['work']['approval_bindings'] = [{'approval_id': 'approval:1', 'subject_digest': 'a' * 64}]
    assert HubExecutionCreate.model_validate(body).model_dump(mode='json') == body
    for extra in ({'wait_seconds': 30}, {'mode': 'blocking'}, {'mode': 'asynchronous'}):
        bad = copy.deepcopy(body)
        bad['execution']['work']['approval_bindings'][0].update(extra)
        with pytest.raises(ValidationError):
            HubExecutionCreate.model_validate(bad)
    for relation in ('condition_change', 'cap_raise', 'resume_unavailable', 'rerun', 'owner_answer'):
        other = copy.deepcopy(raw)
        other['execution']['predecessor'] = {'idempotency_key': 'previous', 'execution_id': 'previous', 'relation': relation}
        if relation == 'owner_answer':
            with pytest.raises(ValidationError):
                HubExecutionCreate.model_validate(other)
        else:
            assert HubExecutionCreate.model_validate(other).execution.predecessor.relation == relation
