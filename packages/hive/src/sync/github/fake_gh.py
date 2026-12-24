#!/usr/bin/python3
"""Synthetic gh for disposable Linux tests. No network or credentials."""
import base64
import fcntl
import hashlib
import json
import os
from pathlib import Path
import sys

root = Path(os.environ["FAKE_GH_DIR"])
lock = (root / "lock").open("a")
fcntl.flock(lock, fcntl.LOCK_EX)
args = sys.argv[1:]
assert args[0] == "api" and args[args.index("--hostname") + 1] == "github.com"
endpoint = args[1]
if os.environ.get("FAKE_GH_CHECK_ENV"):
    assert os.environ["GH_TOKEN"] == "synthetic-token"
    assert not {"CLICOLOR_FORCE", "GH_FORCE_TTY", "GH_DEBUG"} & os.environ.keys()
    for option in ("NO_COLOR", "GH_PROMPT_DISABLED", "GH_NO_UPDATE_NOTIFIER"):
        assert os.environ[option] == "1"
repo = "example/transfer"
release = f"repos/{repo}/releases/77"
seed = "a" * 40
state_file = root / "state"
state = (json.loads(state_file.read_text()) if state_file.exists()
         else dict(tips={}, commits={seed: ["", "README.md", "Original\n"]}, assets=[]))


def fault(name):
    return (root / name).exists()


def emit(response):
    print(json.dumps(response))
    sys.exit(0)


def save():
    state_file.write_text(json.dumps(state))
    if fault("lost"):
        sys.exit("private host diagnostic")


if endpoint == "oversized":
    sys.stdout.write("{}" + " " * (1024 * 1024 - 1))
    sys.exit(0)
if endpoint == "failed":
    print("{}")
    sys.exit("synthetic secret")
if endpoint == "malformed":
    print("synthetic secret")
    sys.exit(0)
if endpoint == "user":
    emit(dict(login="example"))
if endpoint == "repos/" + repo:
    emit(dict(id=101, node_id="R_example", full_name=repo, private=not fault("public"),
              visibility="private", default_branch="main", archived=False, disabled=False,
              permissions=dict(push=not fault("readonly"), pull=True)))
if fault("almost-full") and len(state["assets"]) < 999:
    for i in range(len(state["assets"]), 999):
        state["assets"].append(dict(id=i+1, name=str(i), state="uploaded", size=1))
if endpoint == release:
    if fault("unreadable"):
        sys.exit("no release")
    embedded = [dict(asset, label="x" * 2048) for asset in state["assets"]]
    emit(dict(id=77, immutable=fault("immutable"), draft=False, prerelease=True, assets=embedded))
if endpoint.startswith(release + "/assets?"):
    page = int(endpoint.split("&page=")[1])
    assets = state["assets"]
    if fault("full"):
        assets = [dict(id=i+1, name=str(i), state="uploaded", size=1) for i in range(1000)]
    emit(assets[(page-1)*100:page*100])
if endpoint.startswith("https://uploads.github.com/" + release + "/assets?name="):
    data = Path(args[args.index("--input")+1]).read_bytes()
    name = endpoint.split("=")[1]
    assert data and not fault("immutable")
    assert not any(a["name"] == name for a in state["assets"])
    i = len(state["assets"]) + 1
    (root / f"asset-{i}").write_bytes(data)
    asset = dict(id=i, name=name, state="uploaded", size=len(data))
    state["assets"].append(asset)
    save()
    emit(asset)
if endpoint.startswith(f"repos/{repo}/releases/assets/"):
    assert "Accept: application/octet-stream" in args
    data = (root / ("asset-" + endpoint.split("/")[-1])).read_bytes()
    sys.stdout.buffer.write(data + b"!" if fault("corrupt") else data)
    sys.exit(0)
if endpoint.startswith(f"repos/{repo}/compare/"):
    path, params = endpoint.split("?")
    assert params == "per_page=64&page=1"
    anchor, head = path.split("/")[-1].split("...")
    assert head in state["tips"].values()
    commits = []
    cursor = head
    while cursor != anchor:
        parent = state["commits"][cursor][0]
        commits.append(dict(sha=cursor, parents=[dict(sha=parent)]))
        cursor = parent
    commits.reverse()
    count = len(commits)
    if fault("moved"):
        for branch, tip in state["tips"].items():
            if tip == head:
                state["tips"][branch] = anchor
        save()
    if fault("gap"):
        commits[0]["parents"][0]["sha"] = head
    if fault("short"):
        commits.pop()
    emit(dict(status="ahead", base_commit=dict(sha=anchor),
              merge_base_commit=dict(sha=seed if fault("diverged") else anchor),
              ahead_by=count, behind_by=0, total_commits=count, commits=commits[:64],
              files=[dict(patch="x" * 1100000)] if fault("large-patch") else []))
if endpoint.startswith(f"repos/{repo}/git/"):
    op = endpoint[len(f"repos/{repo}/git/"):]
    oid = op.split("/")[-1]
    if op.startswith("ref/heads/"):
        emit(dict(ref="refs/heads/" + oid,
                  object=dict(type="commit", sha=state["tips"].get(oid, seed))))
    parent, path, body = state["commits"][oid]
    if op.startswith("commits/"):
        if fault("reparent"):
            parent = seed
        parents = [dict(sha=parent)] if parent else []
        emit(dict(sha=oid, tree=dict(sha=oid), parents=parents*2 if fault("merge") else parents))
    if op.startswith("trees/"):
        emit(dict(sha=oid, truncated=False, tree=[
            dict(path=path, type="blob", mode="100644", sha=oid, size=len(body.encode()))]))
    if op.startswith("blobs/"):
        sys.stdout.buffer.write(body.encode())
        sys.exit(0)
if endpoint == "graphql":
    payload = json.loads(Path(args[args.index("--input")+1]).read_bytes())
    assert "createCommitOnBranch" in payload["query"]
    request = payload["variables"]["input"]
    assert request["branch"]["repositoryNameWithOwner"] == repo
    branch = request["branch"]["branchName"]
    parent = request["expectedHeadOid"]
    if parent != state["tips"].get(branch, seed) or fault("stale"):
        sys.exit("FORBIDDEN")
    [change] = request["fileChanges"]["additions"]
    body = base64.b64decode(change["contents"], validate=True).decode()
    oid = hashlib.sha1(json.dumps(request).encode()).hexdigest()
    state["tips"][branch] = oid
    state["commits"][oid] = [parent, change["path"], body]
    save()
    emit(dict(data=dict(createCommitOnBranch=dict(commit=dict(oid=oid)))))
sys.exit("unknown fixture route")
