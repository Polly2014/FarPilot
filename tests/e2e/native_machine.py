#!/usr/bin/env python3
"""Private driver for the macOS native_machine integration test, not an SSH client."""
import fcntl
import json
import os
from pathlib import Path
import pty
import pwd
import re
import select
import shutil
import signal
import socket
import struct
import subprocess
import sys
import termios
import tempfile
import time
from contextlib import ExitStack


ROOT = Path(os.environ["HOME"])


def environment(side):
    home = ROOT / side
    return dict(HOME=str(home), PATH=f"{ROOT}/bin:{os.environ['PATH']}",
                XDG_STATE_HOME=str(home / "state"), XDG_CONFIG_HOME=str(home / ".config"),
                TERM="xterm-256color", SHELL="/bin/sh", LANG="en_US.UTF-8")


def test_transport(request):
    # Do not execute the SSH command string. Only model the fixed discovery
    # operations of Herdr 0.9.5 against the second disposable local installation.
    if not (ROOT / "gateway.sock").is_socket():
        raise SystemExit("unexpected native test target")
    if request == "/bin/sh -s":
        request = sys.stdin.read()
    if "herdr-remote-output-ready:1" in request:
        print("\nherdr-remote-output-ready:1", flush=True)
    if "remote-client-bridge" in request:
        with socket.socket(socket.AF_UNIX) as conn:
            conn.connect(str(ROOT / "gateway.sock"))
            (ROOT / "bridge.pid").write_text(str(os.getpid()))
            while True:
                for source in select.select([0, conn], [], [])[0]:
                    data = os.read(0, 32768) if source == 0 else conn.recv(32768)
                    if not data:
                        return
                    if source == 0:
                        conn.sendall(data)
                    else:
                        sys.stdout.buffer.write(data)
                        sys.stdout.buffer.flush()
    elif "uname -s" in request:
        print("Linux", "x86_64", sep="\n")
    elif "status client --json" in request or "status server --json" in request:
        component = "client" if "status client --json" in request else "server"
        os.execvp("herdr", ["herdr", "status", component, "--json"])
    elif "session list --json" in request:
        os.execvp("herdr", ["herdr", "session", "list", "--json"])
    elif "command -v herdr" in request or "version=" in request:
        if "version=" in request:
            import hashlib
            assert hashlib.sha256(request.encode()).hexdigest() == "5f3fe468c50500a8f1499de2e199ebf0202f3f7ed2e361e1ae0a8fc37a21b1ef"
        print(shutil.which("herdr"))
    else:
        raise SystemExit("unsupported discovery step")


def start_openssh(stack):
    """Use ephemeral keys and a loopback-only sshd under the unprivileged test UID."""
    if os.geteuid() == 0:
        raise RuntimeError("run the OpenSSH lab as a regular user")
    user = pwd.getpwuid(os.geteuid())
    # StrictModes rejects public keys below a world-writable ancestor such as /tmp.
    key_dir = Path(stack.enter_context(tempfile.TemporaryDirectory(dir=user.pw_dir, prefix=".fp-lab-")))
    if not re.fullmatch(r'/[a-zA-Z0-9_./-]+', str(ROOT)):
        raise RuntimeError("unexpected test root")
    for key in ("host", "device"):
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "fixture",
                        "-f", str(ROOT / key)], check=True)
    (ROOT / "known").write_text("test-only " + (ROOT / "host.pub").read_text())
    authorized = key_dir / "authorized"
    public = (ROOT / "device.pub").read_text()
    device = "device_0123456789abcdef0123456789abcdef"
    os.symlink(os.environ["FARPILOT_TEST_BINARY"], ROOT / "farpilot")
    authorized.write_text(
        f'restrict,pty,command="{ROOT}/farpilot gateway attach --device-id {device} '
        f'--socket {ROOT}/unused.sock" {public}')
    authorized.chmod(0o600)
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
    config = ROOT / "server.conf"
    config.write_text(f"""ListenAddress 127.0.0.1
Port {port}
PidFile {ROOT}/sshd.pid
HostKey {ROOT}/host
AuthorizedKeysFile "{authorized}"
AllowUsers {user.pw_name}
StrictModes yes
PermitRootLogin no
UsePAM no
AuthenticationMethods publickey
PasswordAuthentication no
KbdInteractiveAuthentication no
PermitUserEnvironment no
PermitUserRC no
DisableForwarding yes
PermitTTY yes
LogLevel ERROR
""")
    (ROOT / "client.conf").write_text(f"""Host test-only
    HostName 127.0.0.1
    Port {port}
    HostKeyAlias test-only
    IdentityFile {ROOT}/device
    IdentityAgent none
    IdentitiesOnly yes
    UserKnownHostsFile {ROOT}/known
    GlobalKnownHostsFile /dev/null
    StrictHostKeyChecking yes
    BatchMode yes
    ConnectTimeout 5
    ClearAllForwardings yes
""")
    daemon = subprocess.Popen(["/usr/sbin/sshd", "-D", "-e", "-f", str(config)],
                              stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL)
    stack.callback(stop, daemon)
    for _ in range(50):
        if daemon.poll() is not None:
            raise RuntimeError("isolated sshd startup failed")
        if (ROOT / "sshd.pid").is_file():
            break
        time.sleep(.1)
    else:
        raise RuntimeError("isolated sshd did not become ready")
    return authorized, public


def check_baseline(authorized, public):
    result = subprocess.run(["ssh", "test-only", "probe"], env=environment("local"),
                            stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
    assert result.returncode != 0 and b"interactive PTY required" in result.stderr
    rejected = subprocess.run(["herdr", "machine", "add", "test-only"], cwd=ROOT / "local",
                              env=environment("local"), stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=20)
    assert rejected.returncode != 0
    assert not json.loads(cli("local", "machine", "list", "--json"))
    print("OpenSSH: stock terminal-only command rejected non-PTY discovery")
    host = os.environ["FP_TEST_HOST"]
    binding = os.environ["FP_TEST_BINDING"].split(" ssh-ed25519 ", 1)[0]
    assert binding.startswith('restrict,command="/usr/local/bin/farpilot gateway native-ssh ')
    assert binding.endswith(f'--host-id {host}"')
    binding = binding.replace("/usr/local/bin/farpilot", str(ROOT / "farpilot"))

    def bind(target):
        authorized.write_text(f'{binding[:-1].replace(host, target)} --socket {ROOT}/check.sock" {public}')

    bind("host_" + "0" * 32)
    rejected = subprocess.run(["herdr", "machine", "add", "test-only"], cwd=ROOT / "local",
                              env=environment("local"), stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=20)
    assert rejected.returncode != 0 and b"native Host unavailable" in rejected.stderr
    assert not json.loads(cli("local", "machine", "list", "--json"))
    bind(host)
    rejected = subprocess.run(["ssh", "test-only", "not-a-herdr-operation"],
                              env=environment("local"), stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=10)
    assert rejected.returncode != 0 and not rejected.stdout and b"unsupported Herdr request" in rejected.stderr


def cli(side, *args):
    result = subprocess.run(["herdr", *args], cwd=ROOT / side, env=environment(side),
                            stdin=subprocess.DEVNULL, capture_output=True, timeout=15)
    if result.returncode:
        raise RuntimeError(f"Herdr {args[0]} failed on {side}")
    return result.stdout.decode()


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(3)


def abort_lab(signum, _frame):
    raise RuntimeError(f"native lab interrupted by signal {signum}")


def launch(stack, side, *args):
    master, slave = pty.openpty()
    stack.callback(os.close, master)
    stack.callback(os.close, slave)
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 36, 132, 0, 0))
    process = subprocess.Popen(["herdr", *args], cwd=ROOT / side, env=environment(side),
                               stdin=slave, stdout=slave, stderr=slave)
    stack.callback(stop, process)
    return master, process


def verify():
    import pyte

    class Screen(pyte.Screen):
        def report_device_status(self, mode, **kwargs):
            pass

    if ROOT != Path.cwd() or not (ROOT / "gateway.sock").is_socket() or not __debug__:
        raise SystemExit("only run from the Rust native_machine test")
    openssh = "--openssh" in sys.argv
    (ROOT / "bin").mkdir()
    fixture = ROOT / "bin/ssh"
    shutil.copyfile(__file__, fixture)
    fixture.chmod(0o700)
    peer_cli = ROOT / "peer/herdr-fixture"
    shutil.copyfile(__file__, peer_cli)
    peer_cli.chmod(0o700)
    for side in ("local", "peer"):
        config = ROOT / side / ".config/herdr"
        config.mkdir(parents=True)
        (config / "config.toml").write_text("onboarding = false\n[remote]\nmanage_ssh_config = false\n")

    def snapshot(side):
        return json.loads(cli(side, "api", "snapshot"))["result"]["snapshot"]

    def terminal_id():
        return snapshot("peer")["panes"][0]["terminal_id"]

    def read(side):
        return cli(side, "pane", "read", "w1:p1", "--lines", "60")

    screen = Screen(132, 36)
    stream = pyte.ByteStream(screen)

    def pump(seconds, marker=None):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if select.select([master], [], [], 0.05)[0]:
                stream.feed(os.read(master, 65536))
            if marker and marker in "\n".join(screen.display):
                return
        if marker:
            raise RuntimeError("expected test frame did not arrive")

    def keys(*chunks):
        for chunk in chunks:
            os.write(master, chunk.encode())
            pump(0.2)

    with ExitStack() as stack:
        # Unwind the stack before the Rust runner's hard timeout.
        signal.signal(signal.SIGTERM, abort_lab)
        signal.signal(signal.SIGALRM, abort_lab)
        signal.alarm(100)
        for side, label in (("peer", "Remote-Test"), ("local", "Desk")):
            launch(stack, side)
            stack.callback(cli, side, "server", "stop")
            for _ in range(50):
                if json.loads(cli(side, "status", "server", "--json"))["running"]:
                    break
                time.sleep(.1)
            else:
                raise RuntimeError("disposable Herdr failed to start")
            if not snapshot(side)["panes"]:
                cli(side, "workspace", "create", "--focus")
            cli(side, "workspace", "rename", "w1", label)
            cli(side, "pane", "run", "w1:p1", f"echo {side.upper()}_READY")
        if openssh:
            authorized, public = start_openssh(stack)
            check_baseline(authorized, public)
        original = terminal_id()
        cli("peer", "pane", "run", "w1:p1",
            "(n=0; while [ $n -lt 45 ]; do sleep 1; n=$((n+1)); echo tick-$n; done) &")
        assert not json.loads(cli("local", "machine", "list", "--json"))
        cli("local", "machine", "add", "test-only", "--label", "Lab-DevBox")
        assert len(json.loads(cli("local", "machine", "list", "--json"))) == 1
        master, client = launch(stack, "local", "client")
        pump(10, "Remote-Test")
        assert all(label in "\n".join(screen.display) for label in ("Local", "Desk", "Lab-DevBox"))
        if "PEER_READY" not in "\n".join(screen.display):
            keys("\x02", "w", "\x1b[B", "\r")
        pump(5, "PEER_READY")
        keys("echo 你好-NATIVE", "\r")
        pump(0.5)
        assert read("peer").count("你好-NATIVE") >= 2 and "你好-NATIVE" not in read("local")
        for cycle in range(3):
            old = int((ROOT / "bridge.pid").read_text())
            ticks = read("peer").count("\ntick-")
            os.kill(old, signal.SIGTERM)
            pump(0.35)
            marker = f"ONLINE_{cycle}"
            cli("peer", "pane", "run", "w1:p1", f"echo {marker}")
            pump(16, marker)
            pump(1.3)
            assert int((ROOT / "bridge.pid").read_text()) != old
            assert original == terminal_id() and read("peer").count("\ntick-") > ticks
            token = f"INPUT_{cycle}"
            keys(f"echo {token}", "\r")
            pump(0.5)
            assert read("peer").count(token) >= 2 and token not in read("local")
        keys("\x02", "w", "\x1b[A", "\r")
        pump(5, "LOCAL_READY")
        keys("echo BACK_LOCAL", "\r")
        pump(0.5)
        assert read("local").count("BACK_LOCAL") >= 2 and "BACK_LOCAL" not in read("peer")
        if openssh:
            keys("\x02", "q")
            assert client.wait(timeout=6) == 0
            previous_bridge = (ROOT / "bridge.pid").read_text()
            cli("peer", "pane", "run", "w1:p1", "echo CLIENT_WAS_CLOSED")
            screen.reset()
            stream = pyte.ByteStream(screen)
            master, client = launch(stack, "local", "client")
            pump(12, "Remote-Test")
            # The catalog and previous frame can appear before a new connection is ready.
            for _ in range(100):
                pump(.1)
                if (ROOT / "bridge.pid").read_text() != previous_bridge and any(
                        "Lab-DevBox" in line and "●" in line for line in screen.display):
                    break
            else:
                raise RuntimeError("saved Machine did not reconnect")
            assert original == terminal_id()
            if "CLIENT_WAS_CLOSED" not in "\n".join(screen.display):
                keys("\x02", "w", "\x1b[B", "\r")
            pump(6, "CLIENT_WAS_CLOSED")
            keys("echo REOPENED", "\r")
            pump(.5)
            assert read("peer").count("REOPENED") >= 2 and "REOPENED" not in read("local")
            print("OpenSSH: FarPilot native-ssh passed add, reconnect and client reopen")


if __name__ == "__main__":
    if Path(sys.argv[0]).name == "herdr-fixture":
        if sys.argv[1:] not in (["status", "client", "--json"], ["status", "server", "--json"],
                                ["remote-client-bridge"]):
            raise SystemExit("unexpected test operation")
        ROOT = Path(__file__).resolve().parents[1]
        if sys.argv[1:3] == ["status", "client"]:
            status = json.loads(cli("peer", *sys.argv[1:]))
            status["remote_bridge_idle_timeout"] = False
            print(json.dumps(status))
            raise SystemExit(0)
        os.execvpe("herdr", ["herdr", *sys.argv[1:]], environment("peer"))
    elif Path(sys.argv[0]).name == "ssh":
        if "test-only" not in sys.argv:
            raise SystemExit("unexpected test target")
        ROOT = ROOT.parent
        if (ROOT / "client.conf").is_file():
            if "remote-client-bridge" in sys.argv[-1]:
                (ROOT / "bridge.pid").write_text(str(os.getpid()))
            os.execv("/usr/bin/ssh", ["ssh", "-F", str(ROOT / "client.conf"), *sys.argv[1:]])
        test_transport(sys.argv[-1])
    else:
        verify()
