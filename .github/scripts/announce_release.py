"""Posts a finished release to the Tonearm Discord server through a webhook.

Run by .github/workflows/announce.yml. A release counts as finished once it
has the Windows installer and the APK attached and its hand-written notes are
in (GitHub's generated notes end in a "**Full Changelog**" line, which
hand-written ones don't). Each release is posted once: the workflow keeps an
artifact named discord-announced-<tag> after a post, and this script looks
for it first. FORCE=true skips all three checks.
"""

import json
import os
import sys
import urllib.error
import urllib.request

REPO = os.environ["GITHUB_REPOSITORY"]
TOKEN = os.environ["GITHUB_TOKEN"]
TAG = os.environ["TAG"]
FORCE = os.environ.get("FORCE", "").lower() == "true"
WEBHOOK = os.environ.get("DISCORD_WEBHOOK", "").strip()

# The logo's red.
COLOR = 0xD91E2B
# Discord's limits for an embed's description and title.
MAX_DESCRIPTION = 4096
MAX_TITLE = 256
USER_AGENT = "Tonearm release announcer"


def github(path):
    request = urllib.request.Request(
        f"https://api.github.com/repos/{REPO}{path}",
        headers={
            "Authorization": f"Bearer {TOKEN}",
            "Accept": "application/vnd.github+json",
            "User-Agent": USER_AGENT,
        },
    )
    try:
        with urllib.request.urlopen(request) as response:
            return json.load(response)
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return None
        raise


def skip(reason):
    print(f"Not posting {TAG}: {reason}")
    sys.exit(0)


def shorten(notes, link):
    """Cuts notes that don't fit in an embed at a paragraph break."""
    if len(notes) <= MAX_DESCRIPTION:
        return notes
    tail = f"\n\n*The rest is on [GitHub]({link}).*"
    room = MAX_DESCRIPTION - len(tail)
    cut = notes.rfind("\n\n", 0, room)
    if cut < room // 2:
        cut = notes.rfind("\n", 0, room)
    if cut < room // 2:
        cut = room
    return notes[:cut].rstrip() + tail


def main():
    if not WEBHOOK:
        print("::notice::The DISCORD_RELEASE_WEBHOOK secret is not set, so nothing is posted.")
        return

    release = github(f"/releases/tags/{TAG}")
    if release is None:
        skip("there is no release for this tag yet.")
    if release["draft"]:
        skip("the release is a draft.")

    notes = (release.get("body") or "").replace("\r\n", "\n").strip()
    if not FORCE:
        names = [asset["name"] for asset in release.get("assets", [])]
        if not any(name.endswith("-setup.exe") for name in names):
            skip("the Windows installer isn't attached yet.")
        if not any(name.endswith(".apk") for name in names):
            skip("the APK isn't attached yet.")
        if not notes or "**Full Changelog**" in notes:
            skip("the hand-written release notes aren't in yet.")
        marker = github(f"/actions/artifacts?name=discord-announced-{TAG}")
        if marker and any(not a["expired"] for a in marker.get("artifacts", [])):
            skip("it was posted already.")

    link = release["html_url"]
    embed = {
        "title": (release.get("name") or f"Tonearm {TAG}")[:MAX_TITLE],
        "url": link,
        "description": shorten(notes, link) if notes else None,
        "color": COLOR,
    }
    if release.get("published_at"):
        embed["timestamp"] = release["published_at"]
    payload = {
        "embeds": [{k: v for k, v in embed.items() if v is not None}],
        "components": [
            {
                "type": 1,
                "components": [
                    {"type": 2, "style": 5, "label": "View on GitHub", "url": link}
                ],
            }
        ],
        "allowed_mentions": {"parse": []},
    }

    # with_components lets a webhook made in Discord's settings send link
    # buttons; without it Discord drops them.
    separator = "&" if "?" in WEBHOOK else "?"
    request = urllib.request.Request(
        f"{WEBHOOK}{separator}wait=true&with_components=true",
        data=json.dumps(payload).encode(),
        headers={"Content-Type": "application/json", "User-Agent": USER_AGENT},
        method="POST",
    )
    try:
        with urllib.request.urlopen(request) as response:
            response.read()
    except urllib.error.HTTPError as error:
        print(f"::error::Discord refused the post ({error.code}): {error.read().decode(errors='replace')}")
        sys.exit(1)

    print(f"Posted {TAG} to Discord.")
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        output.write("sent=true\n")


main()
