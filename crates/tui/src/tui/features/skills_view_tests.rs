//! The `/skill` manager frame and the read-only skill detail.

use std::collections::BTreeMap;

use otto_controller::management::{
    ManagedSkill, Reply as ManagementReply, Request as Management, SkillInfo, SkillManager,
};
use otto_skill::Skill;

use super::skills::Skills;
use super::{Presenter, Transition};
use crate::tui::backend::{Reply, Request};
use crate::tui::interaction::Activation;

fn skill(name: &str) -> Skill {
    Skill {
        name: name.into(),
        description: format!("{name} description"),
        contract: None,
        directory: format!("/skills/{name}").into(),
        path: format!("/skills/{name}/SKILL.md").into(),
    }
}

fn managed(name: &str) -> ManagedSkill {
    ManagedSkill {
        skill: skill(name),
        enabled: true,
        loaded: true,
    }
}

fn loaded() -> Skills {
    let mut skills = Skills::default();
    skills.receive(Reply::Management(ManagementReply::SkillManager(
        SkillManager {
            global_enabled: true,
            skills: vec![managed("lint"), managed("release")],
        },
    )));
    skills
}

#[test]
fn the_skill_manager_is_a_loading_collection_until_the_inventory_arrives() {
    let view = Skills::default().view();
    assert_eq!(view.title, "Skills");
    assert!(view.collection);
    assert!(view.loading);
    assert_eq!(view.search.as_deref(), Some(""));

    let view = loaded().view();
    assert_eq!(view.title, "Skills");
    assert!(view.collection);
    assert!(!view.loading);
    assert_eq!(
        view.rows
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["lint", "release"]
    );
}

#[test]
fn enter_does_not_open_a_detail_while_a_toggle_is_unconfirmed() {
    let mut skills = loaded();
    assert!(matches!(
        skills.activate(Activation::Action {
            id: "toggle".into(),
            row: Some("lint".into()),
            fields: BTreeMap::new(),
        }),
        Transition::Request(Request::Command(_))
    ));
    assert!(matches!(
        skills.activate(Activation::Open("release".into())),
        Transition::Stay
    ));
    assert!(matches!(
        skills.receive(Reply::Management(ManagementReply::SkillSet(
            "disabled".into()
        ))),
        Transition::Request(Request::Management(Management::SkillManager))
    ));
    assert!(matches!(
        skills.activate(Activation::Open("release".into())),
        Transition::Push(_)
    ));
}

#[test]
fn the_skill_detail_is_read_only_and_loads_the_skill_text() {
    let mut skills = loaded();
    let Transition::Push(mut detail) = skills.activate(Activation::Open("release".into())) else {
        panic!("Enter opens the skill detail");
    };
    assert_eq!(detail.key(), "skill:release");
    assert!(matches!(
        detail.refresh(),
        Some(Request::Management(Management::SkillInfo(name))) if name == "release"
    ));
    let description = "↑/↓ / PgUp/PgDn scroll · Esc back · Viewing never executes this skill";
    let view = detail.view();
    assert_eq!(view.title, "Skill: release (read-only)");
    assert_eq!(view.description, description);
    assert!(view.loading);
    assert_eq!(view.document, "");

    detail.receive(Reply::Management(ManagementReply::SkillInfo(SkillInfo {
        skill: skill("release"),
        body: "Run the release checklist.".into(),
    })));
    let view = detail.view();
    assert_eq!(view.title, "Skill: release (read-only)");
    assert_eq!(view.description, description);
    assert!(!view.loading);
    assert_eq!(
        view.document,
        "Description: release description\nLocation: /skills/release\nSource file: \
         /skills/release/SKILL.md\n\nInstructions (untrusted skill text):\nRun the release checklist."
    );
    assert_eq!(detail.key(), "skill:release");
}
