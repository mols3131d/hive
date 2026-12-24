use std::path::PathBuf;

use clap::Args;

use crate::cli::{AgentRole, DoltTargetArgs, WriteReview};

pub(crate) enum IssueTransitionCommand {
    Select(IssueTransitionArgs),
    Claim(IssueClaimArgs),
    Cancel(IssueReconcileArgs),
    Reopen(IssueReconcileArgs),
    Release(IssueReleaseArgs),
    Recover(IssueReleaseArgs),
    Submit(IssueSubmitArgs),
    SubmitEpic(IssueSubmitEpicArgs),
    RequestChanges(IssueReviewArgs),
    Accept(IssueAcceptArgs),
}

impl IssueTransitionCommand {
    pub(crate) fn args(&self) -> &IssueTransitionArgs {
        match self {
            Self::Select(args) => args,
            Self::Claim(args) => &args.transition,
            Self::Cancel(args) | Self::Reopen(args) => &args.transition,
            Self::Release(args) | Self::Recover(args) => &args.stopped.claim_args.transition,
            Self::Submit(args) => &args.stopped.claim_args.transition,
            Self::SubmitEpic(args) => &args.transition,
            Self::RequestChanges(args) => &args.transition,
            Self::Accept(args) => &args.review.transition,
        }
    }

    pub(in crate::cli) fn assign_role(&mut self, role: Option<AgentRole>) {
        let args = match self {
            Self::Select(args) => args,
            Self::Claim(args) => &mut args.transition,
            Self::Cancel(args) | Self::Reopen(args) => &mut args.transition,
            Self::Release(args) => &mut args.stopped.claim_args.transition,
            // Recovery always requires a reviewed decision for the stopped Claim.
            Self::Recover(_) => return,
            Self::Submit(args) => &mut args.stopped.claim_args.transition,
            Self::SubmitEpic(args) => &mut args.transition,
            Self::RequestChanges(args) => &mut args.transition,
            Self::Accept(args) => &mut args.review.transition,
        };
        args.review.role = role;
    }
}

#[derive(Args)]
pub(crate) struct IssueTransitionArgs {
    /// Exact Issue UUIDv7.
    pub(crate) issue: String,
    /// Exact owning Area UUIDv7 (defaults to the selected workspace’s work-root Area).
    #[arg(long)]
    pub(crate) area: Option<String>,
    /// Operator-selected actor reference.
    #[arg(long)]
    pub(crate) actor: String,
    /// Expected Issue revision as ISSUE=REV.
    #[arg(long)]
    pub(crate) if_match: String,
    /// Exact request UUID.
    #[arg(long)]
    pub(crate) request_id: String,
    #[command(flatten)]
    pub(crate) review: Box<WriteReview>,
    #[command(flatten)]
    pub(crate) target: DoltTargetArgs,
}

#[derive(Args)]
pub(crate) struct IssueClaimArgs {
    #[command(flatten)]
    pub(crate) transition: IssueTransitionArgs,
    /// Exact execution holder reference.
    #[arg(long)]
    pub(crate) holder: String,
}

#[derive(Args)]
pub(crate) struct IssueReconcileArgs {
    #[command(flatten)]
    pub(crate) transition: IssueTransitionArgs,
    /// Reviewed reason for the lifecycle change.
    #[arg(long)]
    pub(crate) reason: String,
}

#[derive(Args)]
pub(crate) struct IssueStopArgs {
    #[command(flatten)]
    pub(crate) claim_args: IssueClaimArgs,
    /// Exact current Claim UUIDv7.
    #[arg(long)]
    pub(crate) claim: String,
    /// Reference selecting the stop attestation.
    #[arg(long)]
    pub(crate) stop_evidence: String,
    /// Source establishing the exact execution stopped (release or submit).
    #[arg(long, conflicts_with = "evidence_file", requires = "stopped_at")]
    pub(crate) stop_source_ref: Option<String>,
    /// Actual RFC 3339 stop observation (release or submit).
    #[arg(long, conflicts_with = "evidence_file", requires = "stop_source_ref")]
    pub(crate) stopped_at: Option<String>,
}

#[derive(Args)]
pub(crate) struct IssueReleaseArgs {
    #[command(flatten)]
    pub(crate) stopped: IssueStopArgs,
    /// Reason for ending execution responsibility.
    #[arg(long)]
    pub(crate) reason: String,
}

#[derive(Args)]
pub(crate) struct IssueSubmitArgs {
    #[command(flatten)]
    pub(crate) stopped: IssueStopArgs,
    /// Reference to the submitted result evidence.
    #[arg(long)]
    pub(crate) evidence: String,
    /// UTF-8 Markdown submission.
    #[arg(long)]
    pub(crate) file: PathBuf,
}

#[derive(Args)]
pub(crate) struct IssueSubmitEpicArgs {
    #[command(flatten)]
    pub(crate) transition: IssueTransitionArgs,
    /// Reference to the submitted result evidence.
    #[arg(long)]
    pub(crate) evidence: String,
    /// UTF-8 Markdown submission.
    #[arg(long)]
    pub(crate) file: PathBuf,
}

#[derive(Args)]
pub(crate) struct IssueReviewArgs {
    #[command(flatten)]
    pub(crate) transition: IssueTransitionArgs,
    /// Exact current submission transition UUIDv7.
    #[arg(long)]
    pub(crate) submission: String,
    /// Reference for this independent review or the authorization in the decision file.
    #[arg(long)]
    pub(crate) approval: String,
    /// UTF-8 Markdown review outcome.
    #[arg(long)]
    pub(crate) file: PathBuf,
    /// Independent reviewer of this submission. Must match actor and issuer.
    #[arg(long, conflicts_with = "evidence_file", requires = "reviewed_at")]
    pub(crate) reviewer_ref: Option<String>,
    /// Actual RFC 3339 time of the independent review.
    #[arg(long, conflicts_with = "evidence_file", requires = "reviewer_ref")]
    pub(crate) reviewed_at: Option<String>,
}

#[derive(Args)]
pub(crate) struct IssueAcceptArgs {
    #[command(flatten)]
    pub(crate) review: IssueReviewArgs,
    /// Exact cancelled immediate child acknowledged in this scope change. Repeat for each.
    #[arg(long)]
    pub(crate) ack_cancelled_child: Vec<String>,
}
