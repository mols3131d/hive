//! Resolve explicit current context through the owned workspace runtime.

use std::path::Path;

use crate::cli::{CommonOptions, ContextResolveArgs, ContextRole};
use crate::error::{ErrorCode, HiveError};

use super::{DoltFailure, DoltSuccess, DoltTarget, is_uuid, is_uuid_v7};

const DEFAULT_BUDGET: usize = 32 * 1024;
const MAX_BUDGET: usize = 64 * 1024;

impl ContextRole {
    pub(super) fn policy_name(self) -> &'static str {
        match self {
            Self::Queen => "Queen",
            Self::Overlord => "Overlord",
            Self::Drone => "Drone",
        }
    }
}

pub(crate) fn resolve(
    common: &CommonOptions,
    args: &ContextResolveArgs,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    let request = validate_request(common, args).map_err(DoltFailure::without_context)?;
    let target = DoltTarget::parse(&args.target).map_err(DoltFailure::without_context)?;
    preflight(common, target, request)
}

#[cfg(target_os = "linux")]
pub(crate) fn resolve_registered(
    common: &CommonOptions,
    args: &ContextResolveArgs,
    workspace: &crate::workspace_config::Candidate,
    target: crate::workspace_runtime::RuntimeTarget<'_>,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    let request = validate_request(common, args).map_err(DoltFailure::without_context)?;
    resolve_workspace(workspace, target, request)
}

#[cfg_attr(
    not(target_os = "linux"),
    allow(
        dead_code,
        reason = "Only Linux assembles Context from an owned runtime"
    )
)]
struct ValidatedRequest<'a> {
    policy_root: &'a Path,
    asset_commit: Option<&'a str>,
    actor_ref: &'a str,
    role: ContextRole,
    bot_id: Option<&'a str>,
    area: Option<&'a str>,
    project: Option<&'a str>,
    issue: Option<&'a str>,
    list_handoffs: bool,
    artifacts: &'a [String],
    evidence_file: Option<&'a Path>,
    invocation_id: Option<&'a str>,
    cursor: Option<&'a str>,
    budget: usize,
}

fn validate_request<'a>(
    common: &'a CommonOptions,
    args: &'a ContextResolveArgs,
) -> Result<ValidatedRequest<'a>, HiveError> {
    let actor = args
        .actor
        .as_deref()
        .ok_or_else(|| invalid("Select an explicit --actor."))?;
    if actor.is_empty()
        || actor.len() > 255
        || actor.trim() != actor
        || actor.chars().any(char::is_control)
    {
        return Err(invalid("Supply a bounded nonempty actor reference."));
    }
    let project = common.project.as_ref().map(|value| value.as_str());
    if [args.area.as_deref(), project, args.bot.as_deref()]
        .into_iter()
        .flatten()
        .any(|id| !is_uuid_v7(id))
    {
        return Err(invalid(
            "Supply exact lowercase UUIDv7 Area, Project and Bot selectors.",
        ));
    }
    if let Some(issue) = &args.issue {
        super::issue::parse_selector(issue)?;
    }
    if args.list_handoffs
        && (args.issue.is_none()
            || !args.include_artifact.is_empty()
            || args.invocation_id.is_some())
    {
        return Err(invalid(
            "Use --list-handoffs with --issue and without body selections or --invocation-id.",
        ));
    }
    if args.include_artifact.len() > crate::cli::MAX_CONTEXT_ARTIFACTS {
        return Err(HiveError::new(
            ErrorCode::ContextLimit,
            "Select at most 25 explicit Artifact bodies.",
        ));
    }
    let mut artifacts = std::collections::BTreeSet::new();
    if args
        .include_artifact
        .iter()
        .any(|id| !is_uuid_v7(id) || !artifacts.insert(id))
    {
        return Err(invalid(
            "Each included Artifact must have a distinct exact lowercase UUIDv7.",
        ));
    }
    if !artifacts.is_empty() && args.issue.is_none() {
        return Err(HiveError::new(
            ErrorCode::Unauthorized,
            "Explicit Artifact body disclosure requires an exact Issue selection.",
        ));
    }
    if !artifacts.is_empty() && args.evidence_file.is_none() {
        return Err(HiveError::new(
            ErrorCode::AuthorityUnverified,
            "Explicit Artifact bodies require current workflow evidence.",
        ));
    }
    if args.invocation_id.as_deref().is_some_and(|id| !is_uuid(id)) {
        return Err(invalid("Supply a canonical lowercase invocation UUID."));
    }
    if args
        .asset_commit
        .as_deref()
        .is_some_and(|commit| !crate::config_git::is_full_lowercase_oid(commit))
    {
        return Err(invalid(
            "Supply a full lowercase Git asset commit object ID.",
        ));
    }
    if args.area.is_none() && project.is_none() && args.issue.is_none() {
        return Err(HiveError::new(
            ErrorCode::AmbiguousScope,
            "Select an Area, Project, or Issue explicitly.",
        ));
    }
    let role = match (args.bot.as_ref(), args.role) {
        (Some(_), Some(ContextRole::Overlord | ContextRole::Drone)) => {
            return Err(invalid("A registered Bot requires the Queen role."));
        }
        (Some(_), _) => ContextRole::Queen,
        (None, Some(role)) => role,
        (None, None) => return Err(invalid("Select a role or a registered Queen.")),
    };
    let budget = match args.budget.as_deref() {
        Some(value) => value
            .parse::<usize>()
            .ok()
            .filter(|bytes| (1..=MAX_BUDGET).contains(bytes))
            .ok_or_else(|| invalid("Supply an inline budget from 1 to 65536 bytes."))?,
        None => DEFAULT_BUDGET,
    };
    Ok(ValidatedRequest {
        policy_root: args.policy_root.as_deref().expect("validated policy root"),
        asset_commit: args.asset_commit.as_deref(),
        actor_ref: actor,
        role,
        bot_id: args.bot.as_deref(),
        area: args.area.as_deref(),
        project,
        issue: args.issue.as_deref(),
        list_handoffs: args.list_handoffs,
        artifacts: &args.include_artifact,
        evidence_file: args.evidence_file.as_deref(),
        invocation_id: args.invocation_id.as_deref(),
        cursor: args.cursor.as_deref(),
        budget,
    })
}

#[cfg(unix)]
fn preflight(
    common: &CommonOptions,
    target: DoltTarget<'_>,
    request: ValidatedRequest<'_>,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    use crate::workspace_config;

    let workspace =
        workspace_config::read_explicit(common.workspace.as_deref().expect("validated workspace"))
            .map_err(DoltFailure::without_context)?;
    if target.workspace_id != workspace.workspace_id() {
        return Err(DoltFailure::without_context(HiveError::new(
            ErrorCode::AuthorityUnverified,
            "The descriptor identity differs from the explicit workspace ID.",
        )));
    }
    resolve_workspace(
        &workspace,
        #[cfg(target_os = "linux")]
        target.into(),
        request,
    )
}

#[cfg(unix)]
fn resolve_workspace(
    workspace: &crate::workspace_config::Candidate,
    #[cfg(target_os = "linux")] target: crate::workspace_runtime::RuntimeTarget<'_>,
    request: ValidatedRequest<'_>,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    use crate::local_path;
    use serde_json::json;

    let policy_revision = workspace.policy_revision();
    let policy = local_path::current_dir()
        .and_then(|cwd| {
            local_path::resolve_path(
                request.policy_root,
                &cwd,
                local_path::absolute_env("HOME").as_deref(),
            )
        })
        .and_then(|root| read_role(&root, policy_revision, request.role))
        .map_err(DoltFailure::without_context)?;
    let context = json!({"policy_revision": policy_revision});
    if !request.list_handoffs && policy.len() > request.budget {
        return Err(DoltFailure::with_context(
            context,
            HiveError::new(
                ErrorCode::ContextLimit,
                "The required Role policy exceeds the inline context budget.",
            )
            .context_limit_ref("role", request.role.policy_name()),
        ));
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use super::context_evidence::EvidenceFile;

        let evidence = request
            .evidence_file
            .map(EvidenceFile::read)
            .transpose()
            .map_err(|error| DoltFailure::with_context(context.clone(), error))?;
        let selection = request.selection(workspace);
        if let Some(file) = &evidence {
            file.preflight(&selection)
                .map_err(|error| DoltFailure::with_context(context.clone(), error))?;
        }
        #[cfg(target_os = "linux")]
        if let Some(asset_commit) = request.asset_commit {
            return crate::workspace_runtime::with_owned_snapshot(workspace, target, |snapshot| {
                request.resolve_at(
                    snapshot,
                    workspace,
                    asset_commit,
                    &policy,
                    evidence.as_ref(),
                    observe_time()?,
                )
            })
            .map_err(|error| DoltFailure::with_context(context, error));
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    if request.evidence_file.is_some() {
        return Err(DoltFailure::with_context(
            context,
            HiveError::new(
                ErrorCode::NotImplemented,
                "Safe context evidence files require Linux or macOS.",
            ),
        ));
    }
    Err(DoltFailure::with_context(
        context,
        HiveError::new(
            ErrorCode::AuthorityUnverified,
            "Current context requires verified pairing of the workspace DB endpoint and asset commit.",
        ),
    ))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl ValidatedRequest<'_> {
    fn selection<'a>(
        &'a self,
        workspace: &'a crate::workspace_config::Candidate,
    ) -> super::context_evidence::Selection<'a> {
        super::context_evidence::Selection {
            workspace_id: workspace.workspace_id(),
            actor_ref: self.actor_ref,
            bot_id: self.bot_id,
            invocation_id: self.invocation_id,
            issue: self.issue,
            area: self.area,
            artifacts: self.artifacts,
        }
    }

    #[cfg(target_os = "linux")]
    fn resolve_at(
        &self,
        snapshot: &mut super::Snapshot,
        workspace: &crate::workspace_config::Candidate,
        asset_commit: &str,
        policy: &str,
        evidence: Option<&super::context_evidence::EvidenceFile>,
        observed_at: time::OffsetDateTime,
    ) -> Result<DoltSuccess, HiveError> {
        // Freshness is checked under the runtime lock on the authenticated snapshot.
        let checked = evidence
            .map(|file| file.validate(&self.selection(workspace), observed_at))
            .transpose()?
            .unwrap_or_default();
        super::context::resolve_snapshot(
            snapshot,
            &workspace.root,
            asset_commit,
            &super::context::SnapshotInputs {
                area: self.area,
                project: self.project,
                issue: self.issue,
                list_handoffs: self.list_handoffs,
                actor_ref: self.actor_ref,
                bot_id: self.bot_id,
                invocation_id: self.invocation_id.unwrap_or_default(),
                role: self.role,
                policy_revision: workspace.policy_revision(),
                role_body: policy,
                budget: self.budget,
                cursor: self.cursor,
                observed_at,
                evidence: checked,
            },
        )
    }
}

/// Use only the existing reference discovery path. It checks exact membership,
/// the Role, optional Queen, pinned assets and applicable Directive receipts.
/// No invocation or body selection is supplied or returned.
#[cfg(target_os = "linux")]
pub(super) fn verify_references(
    snapshot: &mut super::Snapshot,
    workspace: &crate::workspace_config::Candidate,
    common: &CommonOptions,
    args: &crate::cli::ReadinessArgs,
    observed_at: time::OffsetDateTime,
) -> Result<(), HiveError> {
    let context = ContextResolveArgs {
        policy_root: Some(args.policy_root.clone()),
        actor: Some(args.actor.clone()),
        role: Some(args.role),
        bot: args.bot.clone(),
        area: Some(args.area.clone()),
        issue: Some(args.issue.clone()),
        asset_commit: Some(args.asset_commit.clone()),
        list_handoffs: true,
        evidence_file: args.evidence_file.clone(),
        ..Default::default()
    };
    let request = validate_request(common, &context)?;
    let policy = read_role(
        request.policy_root,
        workspace.policy_revision(),
        request.role,
    )?;
    let evidence = request
        .evidence_file
        .map(super::context_evidence::EvidenceFile::read)
        .transpose()?;
    request.resolve_at(
        snapshot,
        workspace,
        &args.asset_commit,
        &policy,
        evidence.as_ref(),
        observed_at,
    )?;
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn observe_time() -> Result<time::OffsetDateTime, HiveError> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| {
            time::OffsetDateTime::from_unix_timestamp_nanos(duration.as_nanos() as i128).ok()
        })
        .ok_or_else(|| {
            HiveError::new(
                ErrorCode::RuntimeUnavailable,
                "The snapshot observation time is unavailable.",
            )
        })
}

#[cfg(not(unix))]
fn preflight(
    _common: &CommonOptions,
    _target: DoltTarget<'_>,
    _request: ValidatedRequest<'_>,
) -> Result<DoltSuccess, Box<DoltFailure>> {
    Err(DoltFailure::without_context(HiveError::new(
        ErrorCode::NotImplemented,
        "Safe workspace descriptor inspection requires Unix.",
    )))
}

#[cfg(unix)]
fn read_role(root: &Path, pinned: &str, role: ContextRole) -> Result<String, HiveError> {
    use crate::config_git;

    let unavailable = || {
        HiveError::new(
            ErrorCode::PolicyUnavailable,
            "The required local Role policy is unavailable.",
        )
    };
    let repository = config_git::verify_workspace(root).map_err(|_| unavailable())?;
    let installed = repository.revision.as_deref().ok_or_else(unavailable)?;
    if installed != pinned {
        return Err(HiveError::new(
            ErrorCode::IncompatiblePolicy,
            "The installed policy commit differs from the workspace descriptor pin.",
        ));
    }
    // The adopted contract owns the role table and the shared identity rules.
    // Read that section from the exact commit, independent of working files.
    let bytes = config_git::read_blob(
        &repository.root,
        installed,
        Path::new("docs/architecture/dolt-mvp-contract.md"),
    )
    .map_err(|_| unavailable())?
    .ok_or_else(unavailable)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| unavailable())?;
    let (_, section) = text
        .split_once("\n### Bot and curated memory\n")
        .ok_or_else(unavailable)?;
    let (body, _) = section
        .split_once("\n#### Continuity boundaries and proposed MVP scope\n")
        .ok_or_else(unavailable)?;
    let body = body.trim();
    let prefix = format!("| {} |", role.policy_name());
    if body.contains('\0')
        || body
            .lines()
            .filter(|line| line.starts_with(&prefix))
            .count()
            != 1
    {
        return Err(unavailable());
    }
    Ok(body.to_owned())
}

fn invalid(message: &'static str) -> HiveError {
    HiveError::new(ErrorCode::InvalidArgument, message)
}
