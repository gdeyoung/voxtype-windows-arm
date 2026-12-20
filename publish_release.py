"""Create the GitHub release for a tag and attach the built installer.

Reads the GitHub token from ~/.netrc at run time, so the token never
appears in a command line, a process argument list, or a log line.

    python publish_release.py v0.1.0
"""

import json
import mimetypes
import os
import sys
import urllib.error
import urllib.parse
import urllib.request
import uuid

REPO = "gdeyoung/voxtype-windows-arm"
INSTALLER = os.path.join(
    os.path.dirname(os.path.abspath(__file__)),
    "installer", "output", "Voxtype-0.1.0-arm64-setup.exe",
)


def token():
    with open(os.path.expanduser("~/.netrc"), encoding="utf-8") as fh:
        for line in fh:
            if "password" in line:
                return line.split()[-1]
    raise SystemExit("no token in ~/.netrc")


TOK = token()


def api(method, url, body=None, raw=None, ctype=None):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    headers = {
        "Authorization": "Bearer " + TOK,
        "User-Agent": "voxtype-release",
        "Accept": "application/vnd.github+json",
    }
    if ctype:
        headers["Content-Type"] = ctype
    if data is not None:
        # GitHub's asset upload rejects a chunked body: it wants the
        # exact length up front.
        headers["Content-Length"] = str(len(data))
    req = urllib.request.Request(url, data=data, method=method, headers=headers)
    try:
        resp = urllib.request.urlopen(req)
        return resp.status, resp.read()
    except urllib.error.HTTPError as exc:
        return exc.code, exc.read()


NOTES = """First release of the Windows-on-ARM64 port of Voxtype.

**ARM64 only.** The installer refuses to run on x64 Windows, where the
binaries could never start.

### What's in it

- Native Win32 on-screen display (waveform overlay), no Electron or Qt
- Global hotkey on the **Copilot key**, detected by sequence so the key
  still works as Copilot for everything else
- Text output via `SendInput`, with a clipboard fallback
- A native **settings GUI** built on the same config schema the TUI uses
- A per-user installer: no administrator rights, no UAC prompt
- Logon registration through `HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run`

### Install

Run `Voxtype-0.1.0-arm64-setup.exe`. It installs to
`%LOCALAPPDATA%\\Programs\\Voxtype`, optionally registers the daemon to
start at sign-in, and opens the settings GUI so you can pick an engine.

### Not yet

Meeting mode, dictation history, and the cloud engines are not wired up on
Windows in this release.
"""


def main():
    tag = sys.argv[1] if len(sys.argv) > 1 else "v0.1.0"

    status, body = api("GET", f"https://api.github.com/repos/{REPO}/releases/tags/{tag}")
    if status == 200:
        release = json.loads(body)
        print(f"release {tag} already exists (id {release['id']})")
    else:
        status, body = api(
            "POST",
            f"https://api.github.com/repos/{REPO}/releases",
            {
                "tag_name": tag,
                "name": f"Voxtype {tag.lstrip('v')} — Windows on ARM64",
                "body": NOTES,
                "draft": False,
                "prerelease": False,
            },
        )
        if status != 201:
            print("create release failed:", status, body.decode()[:600])
            return 1
        release = json.loads(body)
        print(f"created release {tag} (id {release['id']})")

    assets = {a["name"]: a for a in release.get("assets", [])}
    name = os.path.basename(INSTALLER)

    # Replace an asset that is already attached: delete it first so the
    # new upload does not collide on the name.
    if name in assets:
        old_id = assets[name]["id"]
        status, body = api(
            "DELETE", f"https://api.github.com/repos/{REPO}/releases/assets/{old_id}"
        )
        print(f"deleted existing asset {name} (id {old_id}) -> {status}")
        release = json.loads(
            api("GET", f"https://api.github.com/repos/{REPO}/releases/tags/{tag}")[1]
        )

    if not os.path.exists(INSTALLER):
        print(f"installer not built: {INSTALLER}")
        return 1

    payload = open(INSTALLER, "rb").read()
    upload_url = release["upload_url"].split("{")[0]
    # The upload endpoint takes the file bytes as the request body, with
    # the asset name in the `name` query parameter. The templated
    # `upload_url` spells it `{?name,label}`, which the split above drops.
    # A multipart/form-data body is stored verbatim, unparsed.
    upload_url += "?name=" + urllib.parse.quote(name)

    status, body = api(
        "POST",
        upload_url,
        raw=payload,
        ctype="application/octet-stream",
    )
    if status not in (201, 204):
        print("upload failed:", status, body.decode()[:600])
        return 1
    print(f"uploaded {name} ({len(payload)} bytes)")

    status, body = api("GET", f"https://api.github.com/repos/{REPO}/releases/tags/{tag}")
    final = json.loads(body)
    for a in final.get("assets", []):
        print(f"  {a['name']}  {a['size']} bytes")
        print(f"  {a['browser_download_url']}")
    print(f"  release page: {final['html_url']}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
