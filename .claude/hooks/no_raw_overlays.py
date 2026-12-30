"""PreToolUse hook (Write|Edit): refuses new hand-made overlays.

Tonearm's overlays are shared components. New text written to a Kotlin or
Slint file that opens a menu, popup, sheet or dialog any other way is
refused, with the component to use instead. Only the text being written
is checked, so code that is already there never trips it. Text that builds
a shared component itself carries a `shared-overlay` comment.
"""

import json
import re
import sys

PHONE = re.compile(r"\b(DropdownMenu|DropdownMenuItem|Popup|AlertDialog|ModalBottomSheet|BasicAlertDialog|Dialog)\s*\(")
DESKTOP = re.compile(r"\bPopupWindow\b")

PHONE_HELP = (
    "Use the phone's shared overlays instead: `Sheet` (SheetDrag.kt, hosted in App.kt, "
    "as the song menu, sleep timer, Devices and the stealth menu are) with `GrabBar` and the "
    "`ChoiceSheet` look for its content; `Choices.open = ChoiceRequest(...)` for a pick-one "
    "list; `ConfirmDialog` (App.kt) for a question; `CardDialog` (App.kt) for any other dialog; "
    "`PickOver` (NewSheet.kt) for a choice over a dialog; `ChoicePicker` (SettingsScreen.kt) for a "
    "setting's choices; rows from `SwitchSetting`, `SubpageRow`, `ItemRow`."
)
DESKTOP_HELP = (
    "Use the desktop's shared `Overlay` (ui/overlays.slint; centred, or anchored at a button with "
    "`anchored`/`drop`) with `ChoiceRow`, `SettingRow` and `SubpageRow` inside."
)


def main():
    data = json.load(sys.stdin)
    tool = data.get("tool_input", {})
    path = (tool.get("file_path") or "").replace("\\", "/")
    text = tool.get("content") if data.get("tool_name") == "Write" else tool.get("new_string")
    if not text or "shared-overlay" in text:
        return
    if path.endswith(".kt"):
        found, help_text = PHONE.search(text), PHONE_HELP
    elif path.endswith(".slint"):
        found, help_text = DESKTOP.search(text), DESKTOP_HELP
    else:
        return
    if not found:
        return
    reason = (
        f"Refused: `{found.group(0).strip()}` makes a hand-made overlay in {path.rsplit('/', 1)[-1]}. "
        f"{help_text} Search for the existing component before writing UI. Only when building "
        "or changing a shared component itself, put a `// shared-overlay` comment in the new text."
    )
    print(json.dumps({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }
    }))


main()
