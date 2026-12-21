"""Black-box tests with a disposable HOME and no installed Hive or Dolt."""

import json
import os
import shutil
import signal
import subprocess
import tempfile
import unittest
from pathlib import Path

SOURCE = Path(__file__).with_name("hive-dev")
FAKE = r"""#!/usr/bin/python3 -I
import json, os, sys
from pathlib import Path

args = sys.argv[1:]
event = dict(args=args, cwd=os.getcwd(), dev=os.getenv("HIVE_DEV"),
             xdg={k: v for k, v in os.environ.items() if k.startswith("XDG_")},
             reader="HIVE_DOLT_USER" in os.environ or "HIVE_DOLT_PASSWORD" in os.environ)
with open(os.environ["TRACE"], "a") as trace:
    print(json.dumps(event), file=trace)
if args == ["dev", "capability"]:
    if "REPLACE" in os.environ:
        Path(os.environ["REPLACE"]).replace(os.environ["BUILD"])
    sys.stdout.write(os.getenv("CAPABILITY", "hive-dev/1\n"))
    sys.exit(int(os.getenv("PROBE_STATUS", "0")))
print("workflow", sys.stdin.read(), flush=True)
print("diagnostic", file=sys.stderr)
if "SIGNAL" in os.environ:
    os.kill(os.getpid(), int(os.environ["SIGNAL"]))
sys.exit(int(os.getenv("STATUS", "0")))
"""


def executable(path, contents):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(contents)
    path.chmod(0o700)
    return path


class LauncherTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="hive dev ")
        self.addCleanup(temp.cleanup)
        root = Path(temp.name).resolve()
        self.home = root / "user home"
        self.bin = self.home / ".local/bin"
        self.project = root / "client"
        self.other = root / "client two"
        for project in (self.project, self.other):
            (project / ".git").mkdir(parents=True)
        self.regular = executable(self.bin / "hive", "#!/bin/sh\necho regular\n")
        self.build = executable(root / "local build/hive", FAKE)
        self.trace = root / "trace"
        self.xdg = {
            f"XDG_{name}": str(root / name)
            for name in ("CONFIG_HOME", "DATA_HOME", "STATE_HOME", "RUNTIME_DIR", "CACHE_HOME")
        }
        self.env = {
            **self.xdg,
            "HOME": str(self.home),
            "PATH": f"{self.bin}:/usr/bin:/bin",
            "HIVE_DOLT_USER": "fixture",
            "HIVE_DOLT_PASSWORD": "synthetic",
            "BUILD": str(self.build),
            "TRACE": str(self.trace),
        }
        checkout = root / "source"
        checkout.mkdir()
        source = shutil.copy(SOURCE, checkout)
        self.invoke(source, "--install")
        shutil.rmtree(checkout)
        self.invoke("hive-dev", "--select", os.path.relpath(self.build, self.project))

    def invoke(self, *args, cwd=None, status=0, **env):
        result = subprocess.run(
            args,
            check=False,
            cwd=cwd or self.project,
            env={**self.env, **env},
            input="payload",
            capture_output=True,
            text=True,
            timeout=10,
        )
        self.assertEqual(result.returncode, status, result)
        return result

    def events(self):
        return [json.loads(line) for line in self.trace.read_text().splitlines()]

    def test_install_once_and_use_from_multiple_projects(self):
        self.invoke(SOURCE, "--install", status=1)
        self.assertEqual(self.invoke("hive").stdout, "regular\n")
        setup = [
            "config",
            "setup",
            "--workspace-slug",
            "trial",
            "--area",
            "team",
            "--project",
            "example",
        ]
        for root in (self.project, self.other):
            self.invoke("hive-dev", *setup, cwd=root)
            self.assertEqual(list(root.iterdir()), [root / ".git"])
        events = self.events()
        probe = ["dev", "capability"]
        self.assertEqual([e["args"] for e in events], [probe, probe, setup, probe, setup])
        self.assertEqual(
            [e["cwd"] for e in events if e["args"] == setup], [str(self.project), str(self.other)]
        )
        for event in events:
            self.assertEqual(event["dev"], "1")
            self.assertEqual(event["xdg"], self.xdg)
            self.assertFalse(event["reader"])
        self.assertEqual(list(self.home.iterdir()), [self.home / ".local"])
        self.assertEqual(self.regular.read_text(), "#!/bin/sh\necho regular\n")

    def test_workflow_preserves_arguments_streams_exit_and_signal(self):
        args = ["--json", "issue", "note", "", "--body", "$a *\n b ' c"]
        result = self.invoke("hive-dev", *args, STATUS="42", status=42)
        self.assertEqual(self.events()[-1]["args"], args)
        self.assertEqual(result.stdout, "workflow payload\n")
        self.assertEqual(result.stderr, "diagnostic\n")
        self.invoke("hive-dev", "area", "list", SIGNAL="15", status=-signal.SIGTERM)

    def test_hive_project_option_is_not_a_launcher_command(self):
        args = ["--project", "01900000-0000-7000-8000-000000000001", "issue", "ready"]
        self.invoke("hive-dev", *args)
        self.assertEqual(self.events()[-1]["args"], args)

    def test_selections_follow_absolute_config_or_home_fallback(self):
        custom = Path(self.xdg["XDG_CONFIG_HOME"]) / "hive-dev/selected"
        self.assertEqual(custom.readlink(), self.build)
        self.invoke("hive-dev", "issue", "ready", XDG_CONFIG_HOME="relative", status=1)
        self.invoke("hive-dev", "--select", self.build, XDG_CONFIG_HOME="relative")
        self.assertEqual((self.home / ".config/hive-dev/selected").readlink(), self.build)
        self.assertFalse((self.project / "relative").exists())
        self.env.pop("XDG_CONFIG_HOME")
        self.invoke("hive-dev", "issue", "ready")
        self.invoke("hive-dev", "issue", "ready", XDG_CONFIG_HOME="")
        self.invoke("hive-dev", "issue", "ready", HOME="relative", status=1)

    def test_config_cannot_redirect_to_regular_hive(self):
        config = self.home / ".config"
        regular = config / "hive"
        regular.mkdir(parents=True)
        (config / "hive-dev").symlink_to(regular)
        self.invoke("hive-dev", "--select", self.build, XDG_CONFIG_HOME="", status=1)
        self.assertEqual(list(regular.iterdir()), [])

    def test_install_refuses_an_alias_directory_redirected_to_user_bin(self):
        home = self.other / "alternate home"
        alias = home / ".local/lib/hive-dev/alias"
        alias.parent.mkdir(parents=True)
        alias.symlink_to(self.bin)
        self.invoke(SOURCE, "--install", HOME=str(home), status=1)
        self.assertFalse((home / ".local/bin/hive-dev").exists())
        self.assertEqual(self.invoke("hive").stdout, "regular\n")

    def test_native_exec_preserves_pid(self):
        # Use a small native executable to exercise the close-on-exec path.
        binary = self.other / "native hive"
        subprocess.run(
            ["/usr/bin/cc", "-x", "c", "-", "-o", binary],
            check=True,
            env=self.env,
            text=True,
            input=r"""
            #include <stdio.h>
            #include <string.h>
            #include <unistd.h>
            int main(int argc, char **argv) {
                if (argc == 3 && !strcmp(argv[1], "dev") && !strcmp(argv[2], "capability"))
                    puts("hive-dev/1");
                else
                    printf("%ld\n", (long)getpid());
                return 0;
            }
            """,
        )
        self.invoke("hive-dev", "--select", binary)
        with subprocess.Popen(
            ["hive-dev", "issue", "ready"],
            env=self.env,
            cwd=self.project,
            stdout=subprocess.PIPE,
            text=True,
        ) as process:
            stdout, _ = process.communicate(timeout=10)
            self.assertEqual(process.returncode, 0)
            self.assertEqual(int(stdout), process.pid)

    def test_fail_closed_on_every_probe_and_preserve_previous_selection(self):
        other = executable(self.other / "older version", "#!/bin/sh\nexit 2\n")
        self.invoke("hive-dev", "--select", other, status=1)
        self.invoke("hive-dev", "issue", "list")
        before = len(self.events())
        for response in (
            "",
            "hive-dev/2\n",
            "hive-dev/1\n\n",
            "hive-dev/1 \n",
            "extra\nhive-dev/1\n",
        ):
            self.invoke("hive-dev", "issue", "create", CAPABILITY=response, status=1)
        self.invoke("hive-dev", "issue", "create", PROBE_STATUS="1", status=1)
        self.assertEqual([e["args"] for e in self.events()[before:]], [["dev", "capability"]] * 6)
        self.build.unlink()
        self.invoke("hive-dev", "--project-exec", "hive", "issue", "create", status=1)

    def test_probe_and_workflow_share_the_open_build(self):
        old = executable(self.other / "replacement", "#!/bin/sh\nexit 99\n")
        self.invoke("hive-dev", "workspace", "status", REPLACE=str(old))
        self.assertEqual(self.events()[-1]["args"], ["workspace", "status"])
        self.invoke("hive-dev", "workspace", "start", status=1)

    def test_reject_self_and_recursive_wrappers(self):
        link = self.other / "link"
        link.symlink_to(self.bin / "hive-dev")
        wrapper = executable(self.other / "wrapper", '#!/bin/sh\nexec hive-dev "$@"\n')
        for path in (link, wrapper, self.project):
            self.invoke("hive-dev", "--select", path, status=1)

    def test_alias_scoped_to_session_and_project(self):
        sub = self.project / "sub folder"
        sub.mkdir()
        command = 'test -z "${HIVE_DEV+x}${HIVE_DOLT_USER+x}${HIVE_DOLT_PASSWORD+x}" && cd "$1" && hive issue ready'

        def session(target):
            return ("hive-dev", "--project-exec", "sh", "-c", command, "sh", target)

        self.invoke(*session(sub))
        self.assertEqual(self.events()[-1]["cwd"], str(sub))
        self.assertEqual(self.events()[-1]["args"], ["issue", "ready"])
        count = len(self.events())
        escape = self.project / "escape"
        escape.symlink_to(self.other)
        (sub / ".git").write_text("gitdir: synthetic\n")
        for outside in (self.other, escape, sub):
            result = self.invoke(*session(outside), status=1)
            self.assertIn("outside the selected project", result.stderr)
        shim = self.invoke("hive-dev", "--project-exec", "which", "hive").stdout.strip()
        self.invoke(shim, "issue", "ready", status=1)
        self.assertEqual(len(self.events()), count)
        self.assertEqual(self.invoke("hive").stdout, "regular\n")


if __name__ == "__main__":
    unittest.main()
