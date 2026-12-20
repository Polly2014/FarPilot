"""Record or verify unsigned CI previews against independently supplied run metadata."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import zipfile

from release_manifest import digest, validate_repository


def receipt(args):
    validate_repository(args.repository)
    if not re.fullmatch("[0-9a-f]{40}", args.commit) or min(args.run, args.attempt) < 1:
        raise ValueError("invalid CI commit, run or attempt")
    windows = args.target == "windows"
    names = ("farpilot.exe", "managed.zip", "install.ps1") if windows else ("farpilot",)
    hashes = {}
    for name in names:
        path = args.directory / name
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            raise ValueError(f"missing or invalid preview file: {name}")
        hashes[name] = digest(path)
    if windows:
        with zipfile.ZipFile(args.directory / "managed.zip") as archive:
            if sorted(archive.namelist()) != ["farpilot-host-runner.exe", "farpilot.exe"]:
                raise ValueError("unexpected Windows package layout")
            for item in archive.infolist():
                if not 0 < item.file_size <= 64 * 1024 * 1024:
                    raise ValueError("invalid Windows package member size")
                hashes["managed.zip/" + item.filename] = hashlib.sha256(archive.read(item)).hexdigest()
        if hashes["managed.zip/farpilot.exe"] != hashes["farpilot.exe"]:
            raise ValueError("portable and managed CLI differ")
        script = (args.directory / "install.ps1").read_text(encoding="utf-8-sig")
        pins = (
            f"/downloads/{args.commit}'",
            f"$expected = '{hashes['farpilot.exe']}'",
            f"-LocalPackageSha256 '{hashes['managed.zip']}'",
        )
        if not all(pin.lower() in script.lower() for pin in pins):
            raise ValueError("installer build or digest mismatch")
    return {
        "repository": args.repository, "commit": args.commit,
        "run": args.run, "attempt": args.attempt, "target": args.target,
        "sha256": hashes,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=["create", "verify"])
    parser.add_argument("target", choices=["windows", "linux"])
    parser.add_argument("directory", type=Path)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--run", type=int, required=True)
    parser.add_argument("--attempt", type=int, required=True)
    args = parser.parse_args()
    path = args.directory / "preview-receipt.json"
    try:
        if path.is_symlink():
            raise ValueError("linked receipt")
        expected = receipt(args)
        if args.operation == "create":
            path.write_text(json.dumps(expected, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        elif json.loads(path.read_text(encoding="utf-8")) != expected:
            raise ValueError("preview receipt mismatch")
    except (OSError, ValueError, zipfile.BadZipFile) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
