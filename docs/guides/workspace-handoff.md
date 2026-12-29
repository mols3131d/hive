---
description: "Move a stopped Linux workspace between two paired installations, recover an interrupted handoff or publish an approved Task summary on a private GitHub README."
---

# Move a workspace between two Linux installations

Use `hive sync` in operator mode to move **one entire workspace** from A to B and back. The active installation can work offline. During a move both installations may be blocked. Start with disposable synthetic records. Real data migration requires separate approval.

Use the same reviewed Hive build and [Linux prerequisites](wsl2.md#prepare-the-linux-tools) on both sides, including Git and Dolt 2.7.6 on `PATH`. Keep separate, stable local HOME and XDG directories. A must be the sole registered writer and B must have no registration for this workspace. Keep an [independent backup](wsl2.md#back-up-and-restore-separately) and preserve earlier roots. Enrollment changes local registration to a format older clients reject. Do not downgrade, copy registrations or switch state directories to regain access. Concurrent editing, automatic merging, lost-device takeover and rollback of machine or repository history are outside this [protocol](../architecture/dolt-mvp-contract.md#sequential-handoff-179).

## Prepare the two keys

Use a separate, persistent GnuPG home on each device, outside workspaces and Git. Set `GNUPGHOME` to its absolute, symlink-free path in each shell. The directory must belong to you with mode `0700`. The Bash example uses GnuPG 2.4.8. Run once on each device with a different label, protect the keys with a passphrase and retain access for recovery.

```bash
umask 077
export GNUPGHOME="$HOME/hive-transfer-keys"
mkdir -m 700 "$GNUPGHOME"
gpg --quick-gen-key 'Hive installation A' ed25519 sign 0
gpg --list-keys --fingerprint
```

Set `local_key` to the full uppercase 40-hex primary fingerprint without spaces. Add an encryption subkey and export the public certificate.

```bash
gpg --quick-add-key "$local_key" cv25519 encrypt 0
gpg --armor --export "$local_key" > "$GNUPGHOME/local-public.asc"
```

Exchange only these public files. Set `peer_file` to the received file, run `gpg --import "$peer_file"` and check `gpg --list-keys --fingerprint`. Compare both primary fingerprints independently on the two devices. Set `KA` to A's and `KB` to B's on **both** devices. Avoid additional decryption recipients. Hive uses noninteractive GPG with network lookup disabled. Unlock the needed keys in the local GnuPG agent before use.

## Approve and enroll the pair once

Use the same authorized `gh` account on github.com. Choose a dedicated private repository with read and write access, default branch `main`, no other writers and an already seeded control branch. Use `hive-control` or append a hyphen and lowercase letters, digits or hyphens. Reserve that branch for Hive. Choose an existing **published mutable release**, including a published prerelease. A draft, immutable release or release with 1,000 assets cannot receive a new attachment. Hive never creates, rotates or cleans up releases.

Keep the seed commit small. Hive reads existing control files by path at a fixed commit. To confirm that a file is absent from the seed or that `main` has no README, Hive also needs the complete root tree within a 1 MiB response. If it cannot confirm absence, it stops before the new operation. Preserve any existing enrollment and control history.

Set `REPO` to the exact `owner/name`, `BRANCH` to the control branch and `RELEASE` to the numeric release ID. Check both installations against the intended account, repository, release and trusted initial branch tip.

```bash
gh api --hostname github.com user --jq .login
gh api --hostname github.com "repos/$REPO" \
  --jq '[.full_name,.id,.node_id,.visibility,.default_branch,.permissions]'
gh api --hostname github.com "repos/$REPO/releases/$RELEASE" \
  --jq '[.id,.draft,.prerelease,.immutable,(.assets|length)]'
gh api --hostname github.com "repos/$REPO/git/ref/heads/$BRANCH" --jq .object.sha
```

Set `ACCOUNT`, `RID`, `NODE` and `TIP` to the verified login, repository ID, node ID and exact 40-digit lowercase hexadecimal commit ID. Set `A` on the source to its canonical absolute workspace root. Get `W` from `data.workspace_id` in `hive --json workspace status --workspace "$A"` and use that UUID on both devices. Define this helper and array on each side.

```bash
sync_hive() {
  local operation="$1"
  shift
  hive --json sync "$operation" --workspace-id "$W" "$@"
}
pair=(--repo "$REPO" --repo-id "$RID" --node-id "$NODE" --account "$ACCOUNT"
      --release-id "$RELEASE" --control-branch "$BRANCH" --seed "$TIP"
      --source-key "$KA" --receiver-key "$KB")
```

After verifying the sole writer, [prepare and stop A](#offer-from-a). Only after approving the pair, run the corresponding line on each device. Expect `owned` on A and `waiting` on B. Complete both enrollments before offering.

```bash
# A only
sync_hive enroll "${pair[@]}" --device source --workspace "$A" --approve-pair
# B only
sync_hive enroll "${pair[@]}" --device receiver --approve-pair
```

## Offer from A

While running, finish handoff notes, settle pending writes, verify external workers have stopped, release Claims with evidence and quiesce editors. Optionally [export the work selection](getting-started.md#select-a-work-root) separately. Keep Dolt and the Soul Git tree clean. If running, use `hive --json workspace stop --workspace "$A"` and require `data.process_exit` to be `pidfd_verified`. Runtime exit alone cannot establish worker stop.

Set `evidence` to a short nonsecret reference to the actual stop evidence. Add `--include-conversations` to **preview, offer and receive** only when both sides approve private conversation transfer. Otherwise previous conversations stay on their original roots.

```bash
sync_hive preview --stop-evidence "$evidence"
```

Check the recipient, destination, options and pinned revisions. Review **all Projects and committed history**, including historical receipts and Soul Git ancestors. The preview identifies scope and revisions. It cannot screen historical content for secrets. If anything falls outside approval, stop. Local settings, credentials, drafts and external checkouts stay behind. Allow space for staging and restoration. The uncompressed archive is limited to 128 MiB minus 64 KiB and the ciphertext to 128 MiB.

Each installation has a 64 KiB limit for the entire local registration, including the Project list, paths and transfer journal. Preview and offer check that the sender can record later phases before freezing the source. The receiver checks its own registration separately because its path and directory identity depend on the chosen target.

Hive checks the asset tree before approving an offer and again before checkout. Each file or symbolic link counts its full Git blob size at every path, even for identical content. The handoff allows up to 128 MiB in total, 2,048 file and link paths and 2,048 parent directories. Git attributes that expand content through CRLF conversion, identifier substitution or working-tree encoding can block the move. Ordinary local backup and restore retain their existing limits.

Only after review, set `offer_approval` from `data.approval` and repeat the same options. This disables writes on A, uploads a unique encrypted release attachment and publishes a signed offer after reading back the bytes. The control branch retains transfer IDs, generation, decision metadata and digests. Keep evidence references opaque.

```bash
sync_hive offer --stop-evidence "$evidence" --approve "$offer_approval"
sync_hive status --remote
```

If publication is uncertain, keep the source stopped and follow the [interruption procedure](#recover-after-an-interruption).

## Receive and activate on B

A can go offline after the verified offer. On B run `sync_hive status --remote`. Check `data.remote.decision` is `offered` and match `data.remote.transfer_id` to A's `data.transfer_id`. Set `id` to that value and `target` to a fresh canonical absolute path on local Linux storage, outside existing workspaces.

```bash
mkdir -m 700 "$target"
sync_hive receive --target "$target" --transfer-id "$id"
```

Run the command from outside the target. If the staged registration exceeds the limit, use a shorter fresh path and check that the same offer is still pending. If it still cannot fit, withdraw the offer on the sender using the [interruption procedure](#recover-after-an-interruption).

The restore is inactive. Verify the exact offer, target, UUID, revisions, policy and conversation choice against the reviewed source. Only after approving activation, set `activation_approval` from this receive result's `data.approval`.

```bash
sync_hive activate --target "$target" --approve "$activation_approval"
sync_hive status
```

Require `owned` and the intended root. Set `dolt` to its absolute executable path and `port` to a free loopback port. Start explicitly and keep the launch response private.

```bash
hive --json workspace start --workspace "$target" --dolt-bin "$dolt" --port "$port"
```

Choose the work root where you run Task commands. It is separate from the activated data root.

- **New work root** — [Bind the activated workspace](getting-started.md#select-a-work-root) in `scope-bindings.yml`. Use `config setup --workspace-slug` with the intended Area and Project or `config setup --from-file` with the exported selection.
- **Existing portable UUID selection**, including a return to A — Keep the work-root attachment. In `$XDG_CONFIG_HOME/hive/scope-bindings.yml` (default `$HOME/.config/hive/scope-bindings.yml`), find the entry under `workspaces` with the exact `workspace_id`. Change only its `root` to the canonical absolute path of the newly activated workspace. This affects every portable selection using that binding. Running `config setup` again in the same work root returns `ALREADY_EXISTS`.
- **Existing path-based selection** — Preserve `.local/hive/hive.yml` in the old work root. Use the new work root procedure above for the activated workspace.

From the configured work root, run `hive --json config show --scope work-root --verify-runtime`. Verify the active path and the exact workspace, Area and Project UUIDs before proceeding. Run `hive --json task ready` and `hive --json task show "$task_id"` and confirm the original Task. Check history, resolve [fresh Context](cli-verification.md#resume-from-the-work-root-and-task) and acquire a fresh Claim before execution. Prior permissions and worker sessions do not move.

**To return B to A**, finish the new work and repeat [the offer](#offer-from-a) on B using `hive --json workspace stop --workspace "$target"`, new evidence and fresh approval. Repeat [receive and activation](#receive-and-activate-on-b) on A using the new transfer ID and a **new empty root**. Keep the original A root blocked. Keep the same enrollment and key order. Rebind and verify the same Task again.

## Recover after an interruption

Check `sync_hive status` locally and `sync_hive status --remote` when online. Compare the transfer ID, generation, local phase and verified remote decision. Never infer permission from an error, timeout, attachment or README.

If local state changes during a remote check, run status again before acting. A publication can be confirmed even if the following history check or local update fails. Inspect the current transfer on both installations before retrying. Keep the original transfer ID.

- **Sender** — To withdraw before acceptance, set `id` from the local status and run `sync_hive cancel --transfer-id "$id"`. A frozen source can abort locally. Later phases require a verified remote abort or cancellation. After uncertainty, check status and retry cancellation for the same transfer. Resume only when the unchanged source reports `owned`. If the peer accepted, keep the old root blocked and wait for a return offer.
- **Receiver** — After a lost receive or activation response, check `sync_hive status`. If the phase is `received` or `accepting`, do not receive the same offer again. Compare the offer, target root and conversation choice with the transfer you approved. Match `data.snapshot` against the sender’s preview, including `workspace_id`, `policy_revision`, `dolt_commit` and `asset_git_commit`. These are the pins recorded at receive time. Run `sync_hive status --remote` and verify the same offer is still pending. In `accepting`, you can also resume if that exact offer was accepted. After review, use the `data.approval` from that remote check with the same target for `sync_hive activate`. Activation rechecks the local files and the signed decision before granting writes. If an interrupted receive left an unregistered copy, preserve it and receive the still-current offer at a fresh target.
- **Cancelled or replaced offer** — Remote status keeps the old snapshot for inspection and omits `data.approval`. Leave that restore inactive and discard any earlier approval. Wait for a new offer or review the new `data.remote.transfer_id` and [receive it at a fresh target](#receive-and-activate-on-b).
- **Unclear or divergent state** — Stop and preserve the journals, roots, keys, control history and all attachments, including possible orphan uploads. Check permissions and history before retrying. Hive verifies at most 64 control commits since the local anchor. Never reset the branch, replace an attachment or manually promote a backup.

### Catch up after repeated cancellations

After many withdrawals, a blocked installation can be more than 64 control commits behind. If the control history is intact, use the following commands on that installation.

```bash
sync_hive catch-up
sync_hive status --remote
```

Each explicit `catch-up` verifies up to 64 consecutive signed decisions from the previous local anchor. It records the last completed generation owned by the peer and keeps the installation blocked in `waiting`. An offer at the end of a page stays pending. Repeat only while the history is still too long and the local generation advances. Once status succeeds, use the current offer for [receive and activation](#receive-and-activate-on-b).

Catch-up cannot skip acceptance by this installation, reopen the source or repair missing history. If there is no eligible completed generation, follow the [interruption steps](#recover-after-an-interruption) for the local phase.

## Publish a Task summary independently

On the running active installation, choose the Task and write four short, approved plain-text summaries. Use up to 240 characters per field, short words of ASCII letters, digits or Hangul syllables, single spaces and optional trailing commas or periods. Avoid sensitive details, links and mentions. These arguments may appear in shell history. The example uses synthetic text. Keep the same timestamp and arguments for review and publication.

```bash
view_args=(--task '#1' --timestamp "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
           --progress "Review complete" --result "Ready"
           --handoff "Check changes" --verification "Tests passed")
sync_hive view "${view_args[@]}"
```

Review `data.destination`, `data.parent` and the entire `data.readme`. The snapshot includes committed status, a source revision fingerprint and publication time. It precedes the existing UTF-8 root `README.md` on `main` (128 KiB total). Check that no higher-priority README hides it. **Text remains in Git history.** Only after separate approval, set `view_approval` from this preview's `data.approval`.

```bash
sync_hive view "${view_args[@]}" --approve "$view_approval"
```

Check the returned commit and the repository landing page. After an uncertain response, inspect the current README before retrying to avoid a duplicate. Review a fresh preview if the parent or Task changed. A failed or stale view has no effect on handoff or activation.
