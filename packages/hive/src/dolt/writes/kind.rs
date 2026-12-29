//! Stable receipt names and the minimum SQL grants for each mutation.

use serde::{Deserialize, Serialize};

use crate::dolt::{
    area::create as area_create,
    artifact::{create as artifact_create, linked, update as artifact_update},
    bot::{register as bot_register, retire as bot_retire},
    issue,
    project::planning::{self, add_issue},
};

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(in crate::dolt) enum Kind {
    #[serde(rename = "issue.note")]
    Note,
    #[serde(rename = "issue.create")]
    Create,
    #[serde(rename = "issue.update")]
    Update,
    #[serde(rename = "artifact.create")]
    ArtifactCreate,
    #[serde(rename = "artifact.update")]
    ArtifactUpdate,
    #[serde(rename = "area.create")]
    AreaCreate,
    #[serde(rename = "project.create")]
    ProjectCreate,
    #[serde(rename = "project.add-issue")]
    ProjectAddIssue,
    #[serde(rename = "project.set-slug")]
    ProjectSetSlug,
    #[serde(rename = "issue.add-dependency")]
    DependencyAdd,
    #[serde(rename = "issue.remove-dependency")]
    DependencyRemove,
    #[serde(rename = "issue.set-parent")]
    SetParent,
    #[serde(rename = "bot.register")]
    BotRegister,
    #[serde(rename = "bot.retire")]
    BotRetire,
    #[serde(untagged)]
    Transition(issue::transition::Operation),
    #[serde(untagged)]
    Linked(linked::Operation),
}

impl Kind {
    pub(in crate::dolt) fn name(self) -> &'static str {
        match self {
            Self::Note => issue::note::KIND,
            Self::Create => issue::create::KIND,
            Self::Update => issue::update::KIND,
            Self::Linked(op) => op.name(),
            Self::ArtifactCreate => artifact_create::KIND,
            Self::ArtifactUpdate => artifact_update::KIND,
            Self::AreaCreate => area_create::KIND,
            Self::ProjectCreate => planning::CREATE,
            Self::ProjectAddIssue => add_issue::KIND,
            Self::ProjectSetSlug => planning::SET_SLUG,
            Self::DependencyAdd => "issue.add-dependency",
            Self::DependencyRemove => "issue.remove-dependency",
            Self::BotRegister => bot_register::KIND,
            Self::BotRetire => bot_retire::KIND,
            Self::Transition(operation) => operation.name(),
            Self::SetParent => "issue.set-parent",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Note => "Task note",
            Self::Create => "Task create",
            Self::Update => "Task update",
            Self::Linked(op) => super::public::operation(op.name()),
            Self::ArtifactCreate => "Artifact create",
            Self::ArtifactUpdate => "Artifact update",
            Self::AreaCreate => "Area create",
            Self::ProjectCreate => "Project create",
            Self::ProjectAddIssue => "Project add-task",
            Self::ProjectSetSlug => "Project set-slug",
            Self::DependencyAdd | Self::DependencyRemove => "Task dependency",
            Self::BotRegister => "Bot register",
            Self::BotRetire => "Bot retire",
            Self::SetParent => "Task set-parent",
            Self::Transition(operation) => operation.label(),
        }
    }

    pub(super) fn is_dependency(self) -> bool {
        matches!(self, Self::DependencyAdd | Self::DependencyRemove)
    }

    pub(super) fn grants(self, area: Option<&str>) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Transition(operation) => operation.grants(),
            Self::Linked(op) => op.grants(),
            Self::Note => &[
                ("issues", "UPDATE"),
                ("issue_updates", "INSERT"),
                ("operation_receipts", "INSERT"),
            ],
            Self::Update | Self::SetParent => {
                &[("issues", "UPDATE"), ("operation_receipts", "INSERT")]
            }
            Self::DependencyAdd => &[
                ("issues", "UPDATE"),
                ("operation_receipts", "INSERT"),
                ("issue_dependencies", "INSERT"),
            ],
            Self::DependencyRemove => &[
                ("issues", "UPDATE"),
                ("operation_receipts", "INSERT"),
                ("issue_dependencies", "DELETE"),
            ],
            Self::Create => &[
                ("issues", "INSERT"),
                ("workspace_counters", "UPDATE"),
                ("task_schemas", "INSERT"),
                ("operation_receipts", "INSERT"),
            ],
            Self::ArtifactCreate if area.is_some() => &[
                ("artifacts", "INSERT"),
                ("artifact_areas", "INSERT"),
                ("areas", "UPDATE"),
                ("operation_receipts", "INSERT"),
            ],
            Self::ArtifactCreate => &[("artifacts", "INSERT"), ("operation_receipts", "INSERT")],
            Self::ArtifactUpdate => &[("artifacts", "UPDATE"), ("operation_receipts", "INSERT")],
            Self::AreaCreate if area.is_some() => &[
                ("areas", "INSERT"),
                ("areas", "UPDATE"),
                ("operation_receipts", "INSERT"),
            ],
            Self::AreaCreate => &[("areas", "INSERT"), ("operation_receipts", "INSERT")],
            Self::ProjectCreate => &[("projects", "INSERT"), ("operation_receipts", "INSERT")],
            Self::ProjectSetSlug => &[("projects", "UPDATE"), ("operation_receipts", "INSERT")],
            Self::ProjectAddIssue => add_issue::GRANTS,
            Self::BotRegister => &[("bots", "INSERT"), ("operation_receipts", "INSERT")],
            Self::BotRetire => &[("bots", "UPDATE"), ("operation_receipts", "INSERT")],
        }
    }
}
