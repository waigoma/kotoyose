use super::*;

#[tokio::test]
async fn child_turn_uses_legacy_route_declaration_and_windows_cwd() {
    use kotoyose_server::child_hub::ChildHelloInfo;
    for (driver, expected, requested, image, provider, surface, effort) in [
        (
            Driver::Codex,
            "codex.app-server",
            Some("C:\\work\\project"),
            false,
            None,
            Surface::Read,
            None,
        ),
        (
            Driver::Codex,
            "codex.app-server",
            None,
            false,
            None,
            Surface::Full,
            Some("high"),
        ),
        (
            Driver::Claude,
            "claude.agent-sdk",
            None,
            false,
            None,
            Surface::Write,
            None,
        ),
        (
            Driver::Acp,
            "cli.acp",
            None,
            false,
            Some("grok-build"),
            Surface::Write,
            Some("high"),
        ),
        (
            Driver::Acp,
            "cli.acp",
            Some("C:\\work\\project"),
            true,
            Some("cursor-cli"),
            Surface::Full,
            None,
        ),
        (
            Driver::Acp,
            "cli.acp",
            None,
            false,
            Some("agy-cli"),
            Surface::Write,
            None,
        ),
        (
            Driver::Openai,
            "openai.chat",
            None,
            false,
            None,
            Surface::Read,
            None,
        ),
        (
            Driver::Acp,
            "cli.acp",
            None,
            false,
            Some("grok-build"),
            Surface::Read,
            None,
        ),
    ] {
        let mut c = config();
        let mut connection = c.connections["local"].clone();
        connection.driver = driver;
        connection.auth = AuthConfig::Subscription {
            config_dir: None,
            home: None,
        };
        connection.provider = provider.map(str::to_owned);
        c.connections.insert("child".into(), connection);
        c.aliases.insert(
            "remote".into(),
            Alias {
                connection: "child".into(),
                model: "remote-model".into(),
                place: Placement::Child("child".into()),
                surface,
                timeout_seconds: effort.map(|_| 120),
                bare: true,
                cwd: Some("/srv/kotoyose-workspace".into()),
                allow_cwd_override: true,
                cwd_allowed_roots: vec!["C:\\work".into()],
                ..Default::default()
            },
        );
        let (state, _) = state(c, false);
        if effort.is_some() {
            state
                .config
                .write()
                .await
                .settings
                .insert("approval_timeout_seconds".into(), 321.into());
        }
        let mut decl = kotoyose_protocol::bundled_declarations()
            .into_iter()
            .find(|d| d.id == provider.unwrap_or("grok-build"))
            .unwrap();
        let approved = match surface {
            Surface::Read => "read",
            Surface::Write => "write",
            Surface::Full => "unrestricted",
        };
        if driver == Driver::Acp && surface != Surface::Full {
            let pin = decl
                .platforms
                .iter_mut()
                .find(|pin| pin.os == "windows" && pin.arch == "x64")
                .unwrap();
            pin.max_capability = kotoyose_protocol::Capability::Mcp;
        }
        let sha = decl.sha256.clone();
        *state.declarations.write().await = vec![decl];
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        state.child_hub.register_child_with_info(
            "child",
            tx,
            Some(ChildHelloInfo {
                platform: Some("windows-x64".into()),
                providers: vec![
                    json!({"provider":provider.unwrap_or("grok-build"),"sha256":sha,"capability":approved}),
                ],
                ..Default::default()
            }),
        );
        let hub = state.child_hub.clone();
        let peer = tokio::spawn(async move {
            let frame = rx.recv().await.unwrap();
            let p = &frame.payload;
            assert_eq!(p["route"]["driver"], expected);
            assert_eq!(p["route"]["connection"], "child");
            assert_eq!(p["route"]["model"], "remote-model");
            let mut expected_preset = json!({
                "route":"child", "on":"child:child", "bare":true,
                "approval_timeout_seconds":if effort.is_some() { 321 } else { 1800 },
                "timeout_seconds":if effort.is_some() { 120 } else { 300 },
                "allow_cwd_override":true,"cwd_allowed_roots":["C:\\work"],"mcp_refs":[],
            });
            if driver != Driver::Claude {
                expected_preset["agent"] = json!({"place":"host","surface":if surface == Surface::Read { "read" } else { "write" }});
            }
            if let Some(effort) = effort {
                expected_preset["effort"] = json!(effort);
            }
            if surface == Surface::Full {
                expected_preset["allow"] = json!({"full":true});
            }
            assert_eq!(p["preset"], expected_preset);
            let mut expected_route =
                json!({"driver":expected,"connection":"child","model":"remote-model"});
            let mut expected_connection = json!({
                "provider":provider.unwrap_or(match driver { Driver::Codex => "codex", Driver::Claude => "claude", _ => "openai" }),
                "kind":"subscription","on":"child:child","data_policy":"no_training",
            });
            if let Some(profile) = provider {
                expected_route["profile"] = json!(profile);
                expected_connection["profile"] = json!(profile);
            }
            assert_eq!(p["route"], expected_route);
            assert_eq!(p["connection"], expected_connection);

            assert_eq!(p["preset"]["cwd_allowed_roots"], json!(["C:\\work"]));
            if driver != Driver::Claude {
                assert_eq!(p["preset"]["agent"]["place"], "host");
            } else {
                assert!(p["preset"].get("agent").is_none());
            }
            assert_eq!(p["preset"]["on"], "child:child");
            assert_eq!(p["connection"]["kind"], "subscription");
            assert_eq!(p["prompts"], json!([]));
            assert_eq!(p["skills"], json!([]));
            if image {
                assert_eq!(p["prompt"]["parts"][0], json!({"type":"text","text":"hi"}));
                assert_eq!(p["prompt"]["parts"][1]["type"], "image");
            } else {
                assert_eq!(p["prompt"]["text"], "hi");
            }
            if driver == Driver::Acp {
                assert_eq!(p["declaration_sha256"], sha);
                assert_eq!(
                    p["capability"],
                    match surface {
                        Surface::Read => "read",
                        Surface::Write => "write",
                        Surface::Full => "unrestricted",
                    }
                );
                assert_eq!(
                    p["preset"]["allow"]["full"],
                    if surface == Surface::Full {
                        json!(true)
                    } else {
                        Value::Null
                    }
                );
                if surface != Surface::Read {
                    assert_eq!(p["cwd"], requested.unwrap_or("C:\\work"));
                }
            } else if let Some(requested) = requested {
                assert_eq!(p["cwd"], requested);
            } else {
                assert!(p.get("cwd").is_none());
            }
            hub.handle_incoming_frame(
                "child",
                kotoyose_protocol::Frame {
                    stream: frame.stream,
                    kind: "result".into(),
                    payload: json!({"text":"ok"}),
                },
            )
            .await
            .unwrap();
        });
        let content = if image {
            json!([{"type":"text","text":"hi"},{"type":"image_url","image_url":{"url":"https://example.com/image.png"}}])
        } else {
            json!("hi")
        };
        let response = send(&build_router(state),request("POST","/admin/chat/completions",json!({"model":"remote","messages":[{"role":"user","content":content}],"cwd":requested,"reasoning_effort":effort}),None)).await;
        assert_eq!(response.status(), StatusCode::OK);
        peer.await.unwrap();
    }
}
