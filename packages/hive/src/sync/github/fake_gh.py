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
gate = Path(os.environ["FAKE_GH_GATE"]) if "FAKE_GH_GATE" in os.environ else None
if gate and sys.argv[2] == "user" and (gate / "read-back").exists():
    # The next authenticated read begins signed replay. Never hold the
    # fixture's host lock while waiting for actions on the peer.
    with (gate / "resume").open() as resume:
        (gate / "paused").touch()
        fcntl.flock(resume, fcntl.LOCK_SH)
    if (gate / "offline").exists():
        sys.exit("synthetic secret")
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


def record(event):
    with (root / "events").open("a") as log:
        print(event, file=log)


def save(event=None):
    state_file.write_text(json.dumps(state))
    if event:
        record(event)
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
    public = fault("public") or (fault("public-after") and state["tips"])
    emit(dict(id=101, node_id="R_example", full_name=repo, private=not public,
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
        assets = assets + [dict(id=i+1, name=str(i), state="uploaded", size=1)
                           for i in range(len(assets), 1000)]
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
    save("uploaded")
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
        tip = state["tips"].get(oid, seed)
        if fault("moved-ref"):
            (root / "moved-ref").unlink()
            tip = "d" * 40
        emit(dict(ref="refs/heads/" + oid,
                  object=dict(type="commit", sha=tip)))
    parent, path, body = state["commits"][oid]
    if op.startswith("commits/"):
        if fault("reparent"):
            parent = seed
        parents = [dict(sha=parent)] if parent else []
        emit(dict(sha=oid, tree=dict(sha=oid), parents=parents*2 if fault("merge") else parents))
    if op.startswith("trees/"):
        record("tree")
        entries = [dict(path=path, type="blob", mode="100644", sha=oid, size=len(body.encode()))]
        if fault("large-tree") or (fault("large-after") and oid != seed):
            entries.extend(dict(path=f"{i:06}-" + "x" * 100, type="blob",
                                mode="100644", sha=oid, size=10) for i in range(6000))
        if fault("grow-after-read"):
            (root / "large-tree").touch()
        if fault("missing-path"):
            del entries[0]["path"]
        emit(dict(sha="f" * 40 if fault("wrong-tree") else oid,
                  truncated=fault("truncated"), tree=entries))
    if op.startswith("blobs/"):
        assert "Accept: application/vnd.github.raw+json" in args
        if gate and (gate / "mutated").exists():
            (gate / "read-back").touch()
        record("blob")
        data = body.encode()
        if oid == seed and fault("alter-preview"):
            if fault("preview-read"):
                data = b"Modified\n"
            (root / "preview-read").touch()
        if oid in state["tips"].values() and fault("move-after-blob"):
            (root / "moved-ref").touch()
        sys.stdout.buffer.write(data[:-1] if fault("short-blob") else data)
        sys.exit(0)
if endpoint == "graphql":
    assert "Content-Type: application/json" in args and "--method" in args
    payload = json.loads(Path(args[args.index("--input")+1]).read_bytes())
    query = payload["query"].strip()
    if query.startswith("query"):
        record("query")
        assert "followRenames: false" in query
        assert "object(oid: $oid)" in query and "file(path: $path)" in query
        assert "parents(first: 2)" in query
        variables = payload["variables"]
        assert variables["owner"] + "/" + variables["name"] == repo
        assert variables["path"] in ("hive-control.json", "README.md")
        oid = variables["oid"]
        parent, path, body = state["commits"][oid]
        if fault("reparent"):
            parent = seed
        nodes = [dict(oid=parent)] if parent else []
        if fault("merge"):
            nodes = [dict(oid=seed), dict(oid="f" * 40)]
        parents = dict(totalCount=len(nodes), nodes=nodes, pageInfo=dict(hasNextPage=False))
        entry = None
        if path == variables["path"] and not fault("null-file"):
            size = len(body.encode())
            blob = dict(__typename="Blob", oid=oid, byteSize=size)
            entry = dict(name=path, path=path, type="blob", mode=0o100644,
                         oid=oid, size=size, object=blob)
        commit = dict(__typename="Commit", oid=oid, tree=dict(oid=oid), parents=parents, file=entry)
        response = dict(data=dict(repository=dict(id="R_example", object=commit)))
        if fault("omit-file"):
            del commit["file"]
        if fault("partial") or (fault("hide-published") and oid != seed):
            response["errors"] = [dict(message="synthetic secret")]
        if fault("large-query"):
            response["extensions"] = "x" * 1048576
        emit(response)
    assert "createCommitOnBranch" in payload["query"]
    record("mutation")
    if gate:
        (gate / "mutated").touch()
    request = payload["variables"]["input"]
    assert request["branch"]["repositoryNameWithOwner"] == repo
    branch = request["branch"]["branchName"]
    parent = request["expectedHeadOid"]
    if parent != state["tips"].get(branch, seed) or fault("stale"):
        sys.exit("FORBIDDEN")
    if fault("unchanged"):
        save()
        emit(dict(data=None))
    [change] = request["fileChanges"]["additions"]
    body = base64.b64decode(change["contents"], validate=True).decode()
    if fault("competitor"):
        body = "other"
    oid = hashlib.sha1(json.dumps(request).encode()).hexdigest()
    state["tips"][branch] = oid
    state["commits"][oid] = [parent, change["path"], body]
    if fault("successor"):
        state["tips"][branch] = "c" * 40
        state["commits"]["c" * 40] = [oid, change["path"], body + " later"]
    event = "readme"
    if change["path"] == "hive-control.json":
        event = "control"
        if body.startswith("{"):
            event = next(iter(json.loads(body)["decision"]))
    save(event)
    emit(dict(data=dict(createCommitOnBranch=dict(commit=dict(oid=oid)))))
sys.exit("unknown fixture route")
