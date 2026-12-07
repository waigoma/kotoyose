use super::{Caller, target};
use crate::state::AppState;
use kotoyose_domain::{
    ConfigV2, Machine,
    delegation::{TeamPlace, effective_places, team_card},
};
use serde_json::{Value, json};

pub(super) fn add(state: &AppState, config: &ConfigV2, caller: &Caller, value: &mut Value) {
    let Some(frame) = target::team_of(config, caller) else {
        value["hints"] = json!(["You have no team frame; delegate to the named agents above."]);
        return;
    };
    let parent = target::parent_place(config, caller).unwrap_or_default();
    let online = state.child_hub.names();
    let enrolled = state.registered_children();
    let places: Vec<_> = effective_places(&frame, &parent)
        .iter()
        .filter_map(|name| {
            let place = target::place_of(config, caller, name)?;
            let unavailable = match &place.on {
                Machine::Host => None,
                Machine::Child(child) => {
                    let record = enrolled
                        .iter()
                        .find(|entry| entry["name"] == child.as_str());
                    match (record, online.contains(child)) {
                        (Some(entry), _) if entry["revoked"] == true => {
                            Some(format!("Child '{child}' is not enrolled"))
                        }
                        (_, true) => None,
                        (Some(_), false) => Some(format!("Child '{child}' is offline")),
                        (None, false) => Some(format!("Child '{child}' is not enrolled")),
                    }
                }
            };
            Some(TeamPlace {
                name: name.clone(),
                on: place.on,
                default: *name == parent,
                usable: unavailable.is_none(),
                note: unavailable.or_else(|| {
                    place
                        .roots
                        .is_empty()
                        .then(|| "no folder roots; cwd is not accepted".into())
                }),
            })
        })
        .collect();
    let hint = hint(&places, &parent);
    value["team"] = json!(team_card(config, &frame, places));
    value["hints"] = json!([hint]);
}

fn hint(places: &[TeamPlace], parent: &str) -> String {
    if !places.iter().any(|place| place.usable) {
        let reasons = places
            .iter()
            .filter_map(|place| place.note.as_deref())
            .collect::<Vec<_>>()
            .join(", ");
        let reasons = if reasons.is_empty() {
            "no configured places"
        } else {
            &reasons
        };
        format!("No place can run a composed agent right now: {reasons}.")
    } else {
        match places.iter().find(|place| place.default) {
            Some(place) if place.usable => format!("compose.place defaults to {parent}."),
            Some(place) => format!(
                "Your own place {parent} is unavailable ({}); give compose.place.",
                place.note.as_deref().unwrap_or("place is unusable")
            ),
            None => format!("Your own place {parent} is not in team.places; give compose.place."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        auth::AdminAuthConfig, child_registry::ChildRegistry, delegation::GrantSpec,
        routes::chat_turn::TurnOrigin,
    };
    use kotoyose_storage::StoragePool;
    use std::sync::Arc;

    #[test]
    fn enrolled_disconnected_child_is_offline_and_revoked_child_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("children.json"),
            r#"{"children":[{"name":"offline"},{"name":"revoked","revoked":true}],"codes":[]}"#,
        )
        .unwrap();
        let config = ConfigV2::from_yaml_str(
            "
version: 2
connections:
  api: {driver: openai, auth: {kind: local_llm, base_url: 'http://localhost:9'}}
places:
  away: {on: 'child:offline', roots: [/srv]}
  retired: {on: 'child:revoked', roots: [/srv]}
aliases:
  boss: {connection: api, model: m, team: {models: [], toolsets: [], places: [away, retired]}}
",
        )
        .unwrap();
        let state = AppState::new(
            config.clone(),
            None,
            StoragePool::memory(),
            AdminAuthConfig::new("admin", None),
            None,
        );
        *state.child_registry.write().unwrap() = Some(Arc::new(
            ChildRegistry::open(dir.path().into(), "test".into()).unwrap(),
        ));
        let grant = state
            .delegation
            .issue(GrantSpec {
                owner: "admin".into(),
                policy: None,
                parent_alias: "boss".into(),
                parent_conversation_key: "parent".into(),
                approvals: false,
                parent_compose: None,
                origin: TurnOrigin::Direct,
            })
            .unwrap();
        let mut value = json!({});
        add(&state, &config, &Caller::Grant(grant), &mut value);
        assert_eq!(
            value["team"]["places"][0]["note"],
            "Child 'offline' is offline"
        );
        assert_eq!(
            value["team"]["places"][1]["note"],
            "Child 'revoked' is not enrolled"
        );
        assert_eq!(
            value["hints"],
            json!([
                "No place can run a composed agent right now: Child 'offline' is offline, Child 'revoked' is not enrolled."
            ])
        );
    }
}

#[cfg(test)]
#[test]
fn hints_require_an_allowed_usable_default() {
    let other = || TeamPlace {
        name: "other".into(),
        on: Machine::Host,
        default: false,
        usable: true,
        note: None,
    };
    assert_eq!(
        hint(&[other()], "own"),
        "Your own place own is not in team.places; give compose.place."
    );
    let own = TeamPlace {
        name: "own".into(),
        on: Machine::Child("gpu".into()),
        default: true,
        usable: false,
        note: Some("Child 'gpu' is offline".into()),
    };
    assert_eq!(
        hint(&[own, other()], "own"),
        "Your own place own is unavailable (Child 'gpu' is offline); give compose.place."
    );
}
