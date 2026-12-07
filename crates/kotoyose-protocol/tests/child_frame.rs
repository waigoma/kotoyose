use kotoyose_domain::TurnEvent;
use kotoyose_protocol::{
    ChildHello, Frame, MAX_RECORD, MAX_SKILL_TURN_RECORD, MAX_STREAM, ProviderOffer, QuotaRequest,
    SessionCollectDone, SessionCollectRequest, StatusRequest, StatusResult, TurnCancelPayload,
    TurnDonePayload, TurnEventPayload, TurnStartRequest, decode_frame, encode_frame,
};
use serde_json::json;

#[test]
fn frame_round_trip_preserves_stream_kind_and_object_payload() {
    let payload = json!({"text": "hello", "nested": {"ok": true}});
    let encoded = encode_frame(7, "event", &payload).unwrap();
    let frame = decode_frame(&encoded).unwrap();
    assert_eq!(
        frame,
        Frame {
            stream: 7,
            kind: "event".into(),
            payload,
        }
    );
    assert!(encode_frame(0, "hello", &json!({})).is_ok());
    assert!(encode_frame(MAX_STREAM, "ping", &json!({})).is_ok());
    assert!(encode_frame(MAX_STREAM + 1, "ping", &json!({})).is_err());
    assert!(encode_frame(1, "", &json!({})).is_err());
    assert!(encode_frame(1, "event", &json!([1])).is_err());
}

#[test]
fn rejects_oversized_frames_and_non_skill_turns_over_one_mebibyte() {
    let huge = "x".repeat(MAX_RECORD);
    let err = encode_frame(1, "delta", &json!({"text": huge})).unwrap_err();
    assert!(
        err.to_string().contains("length") || err.to_string().contains("frame"),
        "{err}"
    );

    let mut prefix = (MAX_SKILL_TURN_RECORD as u32 + 1).to_be_bytes().to_vec();
    prefix.extend_from_slice(b"{}");
    assert!(decode_frame(&prefix).is_err());

    let body = serde_json::to_vec(&json!({
        "stream": 1,
        "kind": "turn",
        "payload": {"text": "x".repeat(MAX_RECORD)}
    }))
    .unwrap();
    assert!(body.len() > MAX_RECORD);
    assert!(body.len() < MAX_SKILL_TURN_RECORD);
    let mut record = (body.len() as u32).to_be_bytes().to_vec();
    record.extend_from_slice(&body);
    assert!(decode_frame(&record).is_err());
}

#[test]
fn skill_folder_turn_may_exceed_the_legacy_record_limit() {
    let payload =
        json!({"skill_folders": [{"name": "demo", "files": {"a": "x".repeat(MAX_RECORD)}}]});
    let encoded = encode_frame(1, "turn", &payload).unwrap();
    assert!(encoded.len() > MAX_RECORD + 4);
    assert!(encoded.len() <= MAX_SKILL_TURN_RECORD + 4);
    let frame = decode_frame(&encoded).unwrap();
    assert_eq!(frame.kind, "turn");
    assert!(frame.payload["skill_folders"].is_array());
}

#[test]
fn typed_child_payloads_round_trip() {
    let hello = ChildHello {
        protocol: 2,
        version: "2.0.0".into(),
        platform: "linux-x64".into(),
        features: vec!["provider-data/1".into()],
        build_id: Some("dev".into()),
        adapters: vec![],
        mcp: vec![],
        quota_providers: vec![],
        extra: Default::default(),
    };
    let value = serde_json::to_value(&hello).unwrap();
    assert_eq!(value["protocol"], 2);
    assert_eq!(serde_json::from_value::<ChildHello>(value).unwrap(), hello);

    let mut start = TurnStartRequest {
        alias: "cursor".into(),
        conversation_key: Some("c1".into()),
        resume_session_id: None,
        cwd: Some("/work".into()),
        prompt: json!({"text": "hi"}),
        preset: None,
        route: None,
        connection: None,
        prompts: None,
        skills: None,
        skill_folders: None,
        capability: Some("read".into()),
        declaration_sha256: None,
        extra: Default::default(),
    };
    assert_eq!(
        serde_json::from_value::<TurnStartRequest>(serde_json::to_value(&start).unwrap()).unwrap(),
        start
    );

    let encoded = serde_json::to_value(&start).unwrap();
    assert!(encoded.get("resume_session_id").is_none());
    start.resume_session_id = Some("resume-id".into());
    let encoded = serde_json::to_value(&start).unwrap();
    assert_eq!(encoded["resume_session_id"], "resume-id");
    assert_eq!(
        serde_json::from_value::<TurnStartRequest>(encoded).unwrap(),
        start
    );

    let event = TurnEventPayload(TurnEvent::TextDelta {
        text: "a".into(),
        block: None,
    });
    let encoded = serde_json::to_value(&event).unwrap();
    assert_eq!(encoded["type"], "text_delta");
    assert_eq!(
        serde_json::from_value::<TurnEventPayload>(encoded).unwrap(),
        event
    );

    let done = TurnDonePayload {
        text: "bye".into(),
        usage: None,
        runtime_session_id: Some("sess".into()),
        runtime_turn_ref: Some("turn-reference".into()),
        provider: None,
        structured_output: None,
        finish_reason: Some("stop".into()),
    };
    assert_eq!(
        serde_json::from_value::<TurnDonePayload>(serde_json::to_value(&done).unwrap()).unwrap(),
        done
    );
    assert_eq!(
        serde_json::to_value(TurnCancelPayload {}).unwrap(),
        json!({})
    );

    let status = StatusRequest {
        provider: "cursor-cli".into(),
        profile: Some("cursor-cli".into()),
    };
    assert_eq!(
        serde_json::from_value::<StatusRequest>(serde_json::to_value(&status).unwrap()).unwrap(),
        status
    );
    let result = StatusResult {
        state: kotoyose_protocol::LoginState::LoggedIn,
    };
    assert_eq!(serde_json::to_value(&result).unwrap()["state"], "logged_in");

    let quota = QuotaRequest {
        provider: "cursor-cli".into(),
        profile: None,
        command: vec!["status".into()],
    };
    assert_eq!(
        serde_json::from_value::<QuotaRequest>(serde_json::to_value(&quota).unwrap()).unwrap(),
        quota
    );

    let offer = ProviderOffer {
        id: "cursor-cli".into(),
        sha256: "ab".repeat(32),
        document: "{}".into(),
    };
    assert_eq!(
        serde_json::from_value::<ProviderOffer>(serde_json::to_value(&offer).unwrap()).unwrap(),
        offer
    );

    let collect = SessionCollectRequest {
        source_kind: "all".into(),
        since: None,
        max_files: 200,
        max_turns: 2000,
        known_files: None,
    };
    assert_eq!(
        serde_json::from_value::<SessionCollectRequest>(serde_json::to_value(&collect).unwrap())
            .unwrap(),
        collect
    );
    let stats = SessionCollectDone {
        child_origin_hint: Some("personal".into()),
        files_scanned: 1,
        files_skipped_unchanged: 0,
        turns_skipped_since: 0,
        redactions_count: 0,
        truncations_count: 0,
        errors: vec![],
    };
    assert_eq!(
        serde_json::from_value::<SessionCollectDone>(serde_json::to_value(&stats).unwrap())
            .unwrap(),
        stats
    );
}

#[test]
fn tagged_turn_event_with_new_fields_roundtrips() {
    for payload in [
        json!({"type":"tool_call","id":"a","name":"Bash","kind":"execute","title":"ls","status":"pending","input":{"command":"ls"}}),
        json!({"type":"tool_result","id":"a","is_error":true,"summary":"failed","output":{"exit_code":2,"truncated":true}}),
        json!({"type":"usage","prompt_tokens":1,"completion_tokens":2,"cache_read_tokens":0,"cache_write_tokens":0,"cost_usd":null,"context_tokens":123,"context_window":200000}),
    ] {
        let event: TurnEventPayload = serde_json::from_value(payload.clone()).unwrap();
        let frame = encode_frame(7, "turn_event", &serde_json::to_value(&event).unwrap()).unwrap();
        assert_eq!(decode_frame(&frame).unwrap().payload, payload);
    }
}

#[test]
fn legacy_turn_event_without_new_fields_decodes() {
    for payload in [
        json!({"type":"tool_call","id":"a","name":"Bash","kind":"execute","title":"ls","status":"pending"}),
        json!({"type":"tool_result","id":"a","is_error":false,"summary":"done"}),
        json!({"type":"usage","prompt_tokens":1,"completion_tokens":2,"cache_read_tokens":0,"cache_write_tokens":0,"cost_usd":null}),
    ] {
        let frame = encode_frame(7, "turn_event", &payload).unwrap();
        let event: TurnEventPayload =
            serde_json::from_value(decode_frame(&frame).unwrap().payload).unwrap();
        assert_eq!(serde_json::to_value(event).unwrap(), payload);
    }
}

#[test]
fn text_block_is_backward_and_forward_compatible() {
    #[derive(serde::Deserialize, serde::Serialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum Legacy {
        TextDelta { text: String },
    }
    let legacy = Legacy::TextDelta { text: "old".into() };
    let decoded: TurnEventPayload =
        serde_json::from_value(serde_json::to_value(legacy).unwrap()).unwrap();
    assert!(matches!(
        decoded.0,
        TurnEvent::TextDelta { block: None, .. }
    ));
    let current = TurnEvent::TextDelta {
        text: "new".into(),
        block: Some("message:0".into()),
    };
    let wire = serde_json::to_value(TurnEventPayload(current)).unwrap();
    assert_eq!(wire["block"], "message:0");
    assert!(
        matches!(serde_json::from_value::<Legacy>(wire).unwrap(), Legacy::TextDelta { text } if text == "new")
    );
}

#[test]
fn folder_frames_roundtrip() {
    use kotoyose_protocol::{
        FOLDERS_FEATURE, FolderCreateRequest, FolderCreateResult, FolderEntry, FolderListRequest,
        FolderListResult, folder_kinds,
    };
    assert_eq!(FOLDERS_FEATURE, "folders/1");
    assert_eq!(folder_kinds::LIST, "folder_list");
    assert_eq!(folder_kinds::LIST_RESULT, "folder_list_result");
    assert_eq!(folder_kinds::LIST_ERROR, "folder_list_error");
    assert_eq!(folder_kinds::LIST_CANCEL, "folder_list_cancel");
    assert_eq!(folder_kinds::CREATE, "folder_create");
    assert_eq!(folder_kinds::CREATE_RESULT, "folder_create_result");
    assert_eq!(folder_kinds::CREATE_ERROR, "folder_create_error");
    assert_eq!(folder_kinds::CREATE_CANCEL, "folder_create_cancel");

    let list = FolderListRequest {
        path: None,
        roots: vec!["/work".into()],
    };
    let wire = serde_json::to_value(&list).unwrap();
    assert_eq!(wire, json!({"roots": ["/work"]}));
    assert_eq!(
        serde_json::from_value::<FolderListRequest>(wire).unwrap(),
        list
    );

    let result = FolderListResult {
        path: Some("/work/a".into()),
        parent: Some("/work".into()),
        directories: vec![FolderEntry {
            name: "b".into(),
            path: "/work/a/b".into(),
        }],
        truncated: false,
    };
    let frame = encode_frame(
        3,
        folder_kinds::LIST_RESULT,
        &serde_json::to_value(&result).unwrap(),
    )
    .unwrap();
    let back: FolderListResult =
        serde_json::from_value(decode_frame(&frame).unwrap().payload).unwrap();
    assert_eq!(back, result);

    let create = FolderCreateRequest {
        path: "/work/new".into(),
        roots: vec!["/work".into()],
    };
    assert_eq!(
        serde_json::from_value::<FolderCreateRequest>(serde_json::to_value(&create).unwrap())
            .unwrap(),
        create
    );
    let created = FolderCreateResult {
        path: "/work/new".into(),
        created: true,
    };
    assert_eq!(
        serde_json::from_value::<FolderCreateResult>(serde_json::to_value(&created).unwrap())
            .unwrap(),
        created
    );
}

#[test]
fn folder_error_reason_is_additive() {
    use kotoyose_protocol::{FolderErrorPayload, FolderErrorReason};
    // 理由の無い旧 Child の payload はそのまま読め、理由は None になる。
    let old: FolderErrorPayload = serde_json::from_value(json!({"message": "boom"})).unwrap();
    assert_eq!(old.reason, None);
    assert_eq!(old.message, "boom");

    // 理由は snake_case で載り、無いときは項目ごと省く。
    let outside = FolderErrorPayload {
        message: "path is outside the allowed roots".into(),
        reason: Some(FolderErrorReason::OutsideRoots),
    };
    let wire = serde_json::to_value(&outside).unwrap();
    assert_eq!(wire["reason"], "outside_roots");
    assert_eq!(
        serde_json::from_value::<FolderErrorPayload>(wire).unwrap(),
        outside
    );
    let plain = FolderErrorPayload {
        message: "boom".into(),
        reason: None,
    };
    assert_eq!(
        serde_json::to_value(&plain).unwrap(),
        json!({"message": "boom"})
    );
}

#[test]
fn skill_transfer_splits_into_bounded_chunks_that_fit_one_record() {
    use kotoyose_protocol::{
        MAX_SKILL_PUT_CHUNKS, MAX_SKILL_TRANSFER_BYTES, SKILL_PUT_CHUNK_BYTES, SkillPutError,
        skill_kinds, split_skill_transfer,
    };
    let digest = "0123456789abcdef0123456789abcdef";
    let bytes: Vec<u8> = (0..SKILL_PUT_CHUNK_BYTES * 2 + 5)
        .map(|i| (i % 251) as u8)
        .collect();
    let chunks = split_skill_transfer(digest, &bytes).unwrap();
    assert_eq!(chunks.len(), 3);
    assert_eq!(
        chunks.iter().map(|c| (c.seq, c.last)).collect::<Vec<_>>(),
        [(0, false), (1, false), (2, true)]
    );
    let mut joined = Vec::new();
    for chunk in &chunks {
        // フルサイズのチャンクでも、通常レコードの上限に収まる。
        let payload = serde_json::to_value(chunk).unwrap();
        assert!(encode_frame(9, skill_kinds::PUT, &payload).is_ok());
        joined.extend(chunk.decode().unwrap());
    }
    assert_eq!(joined, bytes);

    assert_eq!(
        split_skill_transfer("nope", &bytes).unwrap_err(),
        SkillPutError::Digest
    );
    assert_eq!(
        split_skill_transfer(digest, &[]).unwrap_err(),
        SkillPutError::Size
    );
    assert_eq!(
        split_skill_transfer(digest, &vec![0; MAX_SKILL_TRANSFER_BYTES + 1]).unwrap_err(),
        SkillPutError::Transfer
    );
    assert_eq!(
        split_skill_transfer(digest, &vec![0; MAX_SKILL_TRANSFER_BYTES])
            .unwrap()
            .len(),
        MAX_SKILL_PUT_CHUNKS as usize
    );
}

#[test]
fn skill_put_decode_rejects_hostile_chunks() {
    use kotoyose_protocol::{
        MAX_SKILL_PUT_CHUNKS, SKILL_PUT_CHUNK_BYTES, SkillPutError, SkillPutRequest,
    };
    let ok = SkillPutRequest {
        digest: "0123456789abcdef0123456789abcdef".into(),
        seq: 0,
        last: true,
        data: "aGVsbG8=".into(),
    };
    assert_eq!(ok.decode().unwrap(), b"hello");
    let with = |edit: &dyn Fn(&mut SkillPutRequest)| {
        let mut request = ok.clone();
        edit(&mut request);
        request.decode().unwrap_err()
    };
    assert_eq!(with(&|r| r.digest = "ABC".into()), SkillPutError::Digest);
    assert_eq!(
        with(&|r| r.digest = "0123456789ABCDEF0123456789ABCDEF".into()),
        SkillPutError::Digest
    );
    assert_eq!(
        with(&|r| r.seq = MAX_SKILL_PUT_CHUNKS),
        SkillPutError::Sequence
    );
    assert_eq!(with(&|r| r.data = "!!".into()), SkillPutError::Encoding);
    assert_eq!(with(&|r| r.data = String::new()), SkillPutError::Size);
    assert_eq!(
        with(&|r| r.data = "A".repeat(SKILL_PUT_CHUNK_BYTES * 2)),
        SkillPutError::Size
    );
    // 長さは上限内でも、復号後に上限を超えるチャンクは拒否する。
    use base64::{Engine, engine::general_purpose::STANDARD};
    let over = STANDARD.encode(vec![1u8; SKILL_PUT_CHUNK_BYTES + 1]);
    assert_eq!(with(&|r| r.data = over.clone()), SkillPutError::Size);
}

#[test]
fn skill_cache_payloads_round_trip() {
    use kotoyose_protocol::{SkillHaveResult, SkillPutResult, SkillRef};
    let reference = SkillRef {
        name: "demo".into(),
        digest: "0123456789abcdef0123456789abcdef".into(),
        description: None,
    };
    assert_eq!(
        serde_json::to_value(&reference).unwrap(),
        json!({"name":"demo","digest":"0123456789abcdef0123456789abcdef"})
    );
    let result: SkillPutResult =
        serde_json::from_value(json!({"digest":"d","ok":false,"error":"bad"})).unwrap();
    assert!(!result.ok && !result.complete && result.seq.is_none());
    let have: SkillHaveResult = serde_json::from_value(json!({"missing":["a"]})).unwrap();
    assert_eq!(have.missing, ["a"]);
}

#[test]
fn home_folder_frames_roundtrip() {
    use kotoyose_protocol::{
        FolderErrorPayload, FolderErrorReason, HOME_FOLDERS_FEATURE, HomeFolderListRequest,
        home_folder_kinds as kinds,
    };
    assert_eq!(HOME_FOLDERS_FEATURE, "home-folders/1");
    for (kind, expected, payload) in [
        (kinds::LIST, "home_folder_list", json!({})),
        (
            kinds::LIST,
            "home_folder_list",
            json!({"path":"/users/desktop"}),
        ),
        (
            kinds::LIST_RESULT,
            "home_folder_list_result",
            json!({"directories":[],"truncated":false}),
        ),
        (
            kinds::LIST_ERROR,
            "home_folder_list_error",
            json!({"message":"disabled","reason":"disabled"}),
        ),
        (kinds::LIST_CANCEL, "home_folder_list_cancel", json!({})),
    ] {
        let frame = Frame {
            stream: 8,
            kind: kind.into(),
            payload,
        };
        let parsed =
            decode_frame(&encode_frame(frame.stream, &frame.kind, &frame.payload).unwrap())
                .unwrap();
        assert_eq!(parsed.kind, expected);
        assert_eq!(parsed.payload, frame.payload);
        if kind == kinds::LIST {
            let request: HomeFolderListRequest =
                serde_json::from_value(parsed.payload.clone()).unwrap();
            assert_eq!(serde_json::to_value(request).unwrap(), parsed.payload);
        }
        if kind == kinds::LIST_ERROR {
            let error: FolderErrorPayload = serde_json::from_value(parsed.payload).unwrap();
            assert_eq!(error.reason, Some(FolderErrorReason::Disabled));
        }
    }
}

#[test]
fn handoff_file_frame_round_trips_at_the_transcript_limit() {
    use kotoyose_protocol::{decode_frame, decode_host_frame, encode_frame, handoff};
    let request = handoff::WriteRequest {
        cwd: "/workspace".into(),
        session_key: "new".into(),
        transcript: "\0".repeat(handoff::FILE_LIMIT),
    };
    let value = serde_json::to_value(&request).unwrap();
    let frame = encode_frame(42, handoff::WRITE, &value).unwrap();
    assert!(decode_frame(&frame).is_err());
    let decoded = decode_host_frame(&frame).unwrap();
    let received: handoff::WriteRequest = serde_json::from_value(decoded.payload).unwrap();
    assert_eq!(received.transcript, request.transcript);
    assert!(encode_frame(42, "turn", &value).is_err());

    let result = handoff::WriteResult {
        file: Some(".kotoyose/handoff/new.md".into()),
        reason: None,
    };
    let frame = encode_frame(42, handoff::RESULT, &serde_json::to_value(result).unwrap()).unwrap();
    assert_eq!(decode_frame(&frame).unwrap().kind, handoff::RESULT);
}
