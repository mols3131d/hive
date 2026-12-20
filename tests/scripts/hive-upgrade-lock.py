"""Check upgrade locking and the transition from a root crate to a workspace."""

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time


SOURCE = "https://github.com/mols3131d/hive-system.git"
BRANCH = "fixture"
ARGS = ["--json", "upgrade", "--use-standard-build"]
MARKER = ".hive-upgrade-pending.json"
WRAPPER = """#!/usr/bin/python3
import os
from pathlib import Path
import subprocess
import sys
import time

if sys.argv[2:4] == ["--crate-name", "hive"]:
    linger = subprocess.Popen(["/bin/sleep", "120"], stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                              close_fds=False, start_new_session=True)
    ready = Path(os.environ["FIXTURE_GATE"]) / "ready"
    ready.with_suffix(".tmp").write_text(f"{os.getppid()} {linger.pid}")
    ready.with_suffix(".tmp").rename(ready)
    while not (ready.parent / "release").exists():
        time.sleep(0.02)
    sys.exit(86)
os.execvp(sys.argv[1], sys.argv[1:])
"""


def sha(path):
    with path.open("rb") as stream:
        return hashlib.sha256(stream.read()).hexdigest()


def snapshot(root):
    return {
        name: ((root / name).stat().st_ino, sha(root / name))
        for name in ("bin/hive", ".crates.toml", ".crates2.json")
    }


def live(pid):
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
    except FileNotFoundError:
        return False
    return stat.rsplit(")", 1)[1].split()[0] not in {"Z", "X"}


def until(condition):
    deadline = time.monotonic() + 30
    while not condition():
        assert time.monotonic() < deadline, "timed out waiting for the fixture"
        time.sleep(0.02)


def invoke(hive, env, status, code):
    result = subprocess.run([hive, *ARGS], env=env, capture_output=True, text=True, timeout=15)
    assert result.returncode == status, result
    report = json.loads(result.stdout)
    assert report["error"]["code"] == code, result
    return report["error"]["message"], result.stderr


def exercise(case, hive, env, fixture, kill_parent):
    phase = fixture / case
    phase.mkdir()
    root = hive.parent.parent
    initial = snapshot(root)
    with (phase / "stdout").open("w") as stdout, (phase / "stderr").open("w") as stderr:
        process = subprocess.Popen(
            [hive, *ARGS], env=env | {
                "RUSTC_WRAPPER": str(fixture / "wrapper"),
                "FIXTURE_GATE": str(phase),
            }, stdout=stdout, stderr=stderr, start_new_session=True,
        )
    linger = cargo = None
    try:
        def ready():
            assert process.poll() is None, (phase / "stderr").read_text()
            return (phase / "ready").exists()

        until(ready)
        cargo, linger = map(int, (phase / "ready").read_text().split())
        assert live(cargo) and live(linger)
        assert (root / MARKER).exists() and snapshot(root) == initial
        invoke(hive, env, 5, "LOCK_BUSY")
        if kill_parent:
            process.kill()
            assert process.wait(timeout=10) == -9
            assert live(cargo) and live(linger)
            invoke(hive, env, 5, "LOCK_BUSY")

        (phase / "release").touch()
        until(lambda: not live(cargo))
        if not kill_parent:
            assert process.wait(timeout=10) == 7
            assert "unchanged" in (phase / "stdout").read_text()
            assert not (root / MARKER).exists()

        # After Cargo exits only the bounded supervisor can briefly retain
        # the lock. The detached child must still be alive when Hive acquires it.
        assert live(linger)
        recovery_env = env | {"PATH": f"{fixture / 'poison'}:{env['PATH']}"}
        if kill_parent:
            def recovered():
                result = subprocess.run(
                    [hive, *ARGS], env=recovery_env, capture_output=True, text=True, timeout=10,
                )
                if result.returncode == 5:
                    assert json.loads(result.stdout)["error"]["code"] == "LOCK_BUSY", result
                    assert live(linger)
                    return False
                assert result.returncode == 7, result
                assert "previous upgrade was interrupted" in result.stdout, result
                assert "fixture Cargo probe" not in result.stderr, result
                return True

            until(recovered)
        else:
            message, diagnostics = invoke(hive, recovery_env, 7, "IO_ERROR")
            assert "unchanged" in message and "fixture Cargo probe" in diagnostics
        assert live(linger) and snapshot(root) == initial
        assert not (root / MARKER).exists()
        print(f"PASS {case}: Cargo PID {cargo} exited and detached PID {linger} was still alive")
    finally:
        (phase / "release").touch()
        if process.poll() is None:
            process.kill()
            process.wait(timeout=10)
        if cargo and live(cargo):
            os.kill(cargo, 15)
        if linger and live(linger):
            os.kill(linger, 15)


def main(hive_binary, cargo):
    assert subprocess.check_output([cargo, "--version"], text=True).startswith("cargo 1.100.0 ")
    with tempfile.TemporaryDirectory(prefix="hive-upgrade-lock-") as name:
        fixture = Path(name)
        repo = fixture / "source"
        root = fixture / "install"
        for directory in [repo / "src", fixture / "home", fixture / "cargo", fixture / "poison"]:
            directory.mkdir(parents=True)
        env = {
            "HOME": str(fixture / "home"),
            "CARGO_HOME": str(fixture / "cargo"),
            "CARGO_NET_GIT_FETCH_WITH_CLI": "true",
            "GIT_CONFIG_GLOBAL": str(fixture / "gitconfig"),
            "GIT_CONFIG_NOSYSTEM": "1",
            "PATH": f"{root / 'bin'}:{cargo.parent}:/usr/local/bin:/usr/bin:/bin",
        }

        def git(*args):
            subprocess.run(["git", *args], env=env, cwd=repo, check=True, capture_output=True)

        git("init", "-b", BRANCH)
        git("config", "user.name", "Fixture")
        git("config", "user.email", "fixture@example.invalid")
        git("config", "--global", f"url.{repo.as_uri()}.insteadOf", SOURCE)
        (repo / "Cargo.toml").write_text('[package]\nname = "hive"\nversion = "0.1.0"\nedition = "2024"\n')
        source = repo / "src/main.rs"
        source.write_text('fn main() { println!("initial"); }\n')
        subprocess.run([cargo, "generate-lockfile", "--offline"], env=env, cwd=repo, check=True)
        git("add", ".")
        git("commit", "-m", "initial")
        subprocess.run([cargo, "install", "--locked", "--git", SOURCE, "--branch", BRANCH,
                        "--root", root, "--bin", "hive", "hive"],
                       env=env, cwd=fixture, check=True)
        hive = root / "bin/hive"
        # Tracking is real Cargo output. Use the Hive CLI under test at the
        # tracked location so the fixture itself needs no Hive dependencies.
        shutil.copy2(hive_binary, hive)
        package = repo / "packages/hive"
        package.mkdir(parents=True)
        (repo / "Cargo.toml").rename(package / "Cargo.toml")
        (repo / "src").rename(package / "src")
        (repo / "Cargo.toml").write_text('[workspace]\nmembers = ["packages/hive"]\nresolver = "3"\n')
        (package / "src/main.rs").write_text('fn main() { println!("next"); }\n')
        git("add", ".")
        git("commit", "-m", "move hive into the workspace")
        wrapper = fixture / "wrapper"
        wrapper.write_text(WRAPPER)
        wrapper.chmod(0o755)
        poison = fixture / "poison/cargo"
        poison.write_text("#!/bin/sh\necho fixture Cargo probe >&2\nexit 123\n")
        poison.chmod(0o755)
        exercise("normal failure", hive, env, fixture, kill_parent=False)
        exercise("killed parent", hive, env, fixture, kill_parent=True)
        report = json.loads(subprocess.check_output([hive, *ARGS], env=env, timeout=30))
        assert report["data"]["status"] == "updated", report
        assert subprocess.check_output([hive], env=env, text=True) == "next\n"
        assert not (root / MARKER).exists()
        print("PASS upgrade from root crate to workspace member")


if __name__ == "__main__":
    main(*(Path(arg).resolve() for arg in sys.argv[1:]))
