"""Isolated Herdr compatibility checks. No production endpoint or profile is needed."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import tempfile
import zipfile


UPSTREAM = "herdrdev/herdr"
SYSTEMS = ("linux", "macos", "windows")
FRAME = (Path(__file__).resolve().parents[1] / "crates/farpilot-core/src/frame.rs").read_text()
BASELINE = "v" + re.search(r'NATIVE_HERDR_VERSION: &str = "([0-9.]+)"', FRAME)[1]
PROTOCOL = int(re.search(r"NATIVE_HERDR_PROTOCOL: u64 = (\d+)", FRAME)[1])
REQUIRED = {"surface_interest", "presentation_effects_fence", "health_check"}
LIMIT = 128 * 1024 * 1024


def gh(*args):
    return subprocess.check_output(["gh", *args], text=True, timeout=60)


def validate_tag(tag):
    if not re.fullmatch(r"v[0-9]{1,6}\.[0-9]{1,6}\.[0-9]{1,6}", tag):
        raise ValueError("expected a stable vX.Y.Z release")
    return tag


def validate_release(release, tag):
    if release["draft"] or release["prerelease"] or release["tag_name"] != validate_tag(tag):
        raise ValueError("not the requested stable Herdr release")


def issue_title(tag):
    return f"[Herdr compatibility] {validate_tag(tag)}"


def reported(tag):
    issues = gh("api", "--paginate", "repos/{owner}/{repo}/issues?state=all&per_page=100",
                "--jq", '.[] | select(.pull_request == null and .user.login == "github-actions[bot]") | .title')
    return issue_title(tag) in issues.splitlines()


def should_run(tag, event, already_reported):
    return event != "schedule" or (tag != BASELINE and not already_reported)


def output(name, value):
    with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as stream:
        print(f"{name}={value}", file=stream)


def summary(text):
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as stream:
        print(text, file=stream)


def plan(requested):
    event = os.environ["GITHUB_EVENT_NAME"]
    if event == "pull_request":
        requested = BASELINE
    endpoint = "latest" if requested == "latest" else f"tags/{validate_tag(requested)}"
    release = json.loads(gh("api", f"repos/{UPSTREAM}/releases/{endpoint}"))
    tag = validate_tag(release["tag_name"])
    validate_release(release, tag if requested == "latest" else requested)
    run = should_run(tag, event, event == "schedule" and tag != BASELINE and reported(tag))
    output("tag", tag)
    output("run", str(run).lower())
    summary(f"Herdr {tag} · FarPilot baseline {BASELINE} · "
            + ("testing" if run else "skipped: baseline or previously reported release"))


def install(data, digest, binary):
    if not data or len(data) > LIMIT or digest != "sha256:" + hashlib.sha256(data).hexdigest():
        raise ValueError("missing or mismatched upstream SHA-256")
    if binary.name == "herdr.exe":
        with zipfile.ZipFile(io.BytesIO(data)) as archive:
            if archive.namelist().count("herdr.exe") != 1:
                raise ValueError("expected one root herdr.exe")
            if not 0 < archive.getinfo("herdr.exe").file_size <= LIMIT:
                raise ValueError("invalid executable size")
            data = archive.read("herdr.exe")
    with binary.open("xb") as stream:
        stream.write(data)
    binary.chmod(0o700)


def download(tag, directory):
    system = {"Linux": "linux", "Darwin": "macos", "Windows": "windows"}[platform.system()]
    arch = {"amd64": "x86_64", "x86_64": "x86_64", "arm64": "aarch64",
            "aarch64": "aarch64"}[platform.machine().lower()]
    name = f"herdr-{system}-{arch}" + (".zip" if system == "windows" else "")
    release = json.loads(gh("api", f"repos/{UPSTREAM}/releases/tags/{tag}"))
    validate_release(release, tag)
    asset, = [a for a in release["assets"] if a["name"] == name]
    if not 0 < asset["size"] <= LIMIT or not re.fullmatch("sha256:[a-f0-9]{64}", asset.get("digest") or ""):
        raise ValueError("unverifiable release asset")
    data = subprocess.check_output(
        ["gh", "api", f"repos/{UPSTREAM}/releases/assets/{int(asset['id'])}",
         "-H", "Accept: application/octet-stream"], timeout=240)
    if len(data) != asset["size"]:
        raise ValueError("incomplete release asset")
    directory.mkdir(mode=0o700)
    binary = directory / ("herdr.exe" if system == "windows" else "herdr")
    install(data, asset["digest"], binary)
    summary(f"Verified `{name}` · `{asset['digest']}`")


def compare(client, tag):
    if (client.get("version") != tag[1:] or client.get("channel") != "stable"
            or type(client.get("protocol")) is not int
            or type(client.get("endpoint_protocol_generation")) is not int
            or type(client.get("remote_host_bridge")) is not bool
            or not isinstance(client.get("endpoint_capabilities"), list)):
        raise ValueError("unexpected Herdr status schema or version")
    missing = REQUIRED.difference(client["endpoint_capabilities"])
    for field, expected in (("protocol", PROTOCOL), ("endpoint_protocol_generation", 1),
                            ("remote_host_bridge", True)):
        if client[field] != expected:
            missing.add(field)
    return {"protocol": client["protocol"], "generation": client["endpoint_protocol_generation"],
            "idle_timeout": client.get("remote_bridge_idle_timeout") is True,
            "missing": sorted(missing)}


def probe(tag, directory):
    binary = directory.resolve() / ("herdr.exe" if os.name == "nt" else "herdr")
    with tempfile.TemporaryDirectory() as home:
        env = {k: os.environ[k] for k in ("PATH", "SystemRoot", "WINDIR", "TEMP", "TMP") if k in os.environ}
        env.update(dict.fromkeys(("HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA",
                                  "XDG_STATE_HOME", "XDG_CONFIG_HOME"), home))
        proc = subprocess.run([binary, "status", "client", "--json"], env=env, cwd=home,
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=20, check=True)
    report = compare(json.loads(proc.stdout), tag)
    output("report", json.dumps(report, separators=(",", ":")))
    output("admitted", str(tag == BASELINE and not report["missing"]).lower())
    summary(f"Client: `{json.dumps(report)}`")


def verdict(tag, reports, native):
    if set(reports) != set(SYSTEMS):
        return "inconclusive"
    if any(report["missing"] for report in reports.values()):
        return "incompatible"
    if tag != BASELINE:
        return "unsupported"
    return "passed" if native == "passed" else "inconclusive"


def report(tag, directory):
    rows = ["| Platform | Protocol | Generation | Optional idle timeout | Required differences |",
            "|---|---|---|---|---|"]
    reports = {}
    for system in SYSTEMS:
        path = directory / f"{system}.json"
        if not path.is_file():
            rows.append(f"| {system} | — | — | — | not verified |")
            continue
        item = json.loads(path.read_text(encoding="utf-8"))
        reports[system] = item
        delta = ", ".join(item["missing"]) or "none"
        rows.append(f"| {system} | {item['protocol']} | {item['generation']} | {item['idle_timeout']} | {delta} |")
    native = "passed" if (directory / "native-passed").exists() else "not verified"
    result = verdict(tag, reports, native)
    text = "\n".join([
        f"# Herdr {tag}: {result}", "", f"Admission pin: {BASELINE}, protocol {PROTOCOL}.",
        "", *rows, "", f"macOS isolated Machine labs (including OpenSSH): **{native}**.",
        "Windows and Linux are client probes only. No real cross-OS connection was tested.",
        "Unsupported means outside FarPilot's version pin, not proof of an upstream regression.",
        "Inconclusive means incomplete evidence; check the job logs before filing an issue.",
    ])
    summary(text)
    Path("compatibility.md").write_text(text + "\n", encoding="utf-8")
    output("verdict", result)


def notify(tag):
    if reported(tag):
        return
    url = f"https://github.com/{os.environ['GITHUB_REPOSITORY']}/actions/runs/{int(os.environ['GITHUB_RUN_ID'])}"
    gh("issue", "create", "--title", issue_title(tag), "--body",
       f"Herdr {tag} is outside the supported version or required capability set. "
       f"Review the [isolated report]({url}) before changing any compatibility policy. "
       "No deployment, upgrade or automatic adaptation was performed.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=("plan", "download", "probe", "report", "notify"))
    parser.add_argument("tag")
    parser.add_argument("directory", nargs="?", type=Path)
    args = parser.parse_args()
    if args.action == "plan":
        plan(args.tag)
    elif args.action == "notify":
        notify(validate_tag(args.tag))
    else:
        if args.directory is None:
            parser.error("missing lab directory")
        {"download": download, "probe": probe, "report": report}[args.action](
            validate_tag(args.tag), args.directory)
