#!/usr/bin/env python3
"""Walks the iPhone app's v1 screens in the iOS Simulator, against the made-up fixture computer.

    python3 mobile/ios/ci/screens.py [--app Loomfox.app] [--fixture BIN] [--out DIR] [--udid UDID]

With no --app it builds the debug app for the Simulator, and with no --fixture it builds
`phone_fixture` (crates/loomfox-bridge/examples). It uses --udid (or SIMULATOR), else the one
booted simulator, else boots the newest iPhone it finds.

The iPhone twin of mobile/android/ci/screens.py, and it shares that script's fixture and its
waits. The fixture serves four made-up companies with HOME, LOOMFOX_STATE_DIR and PATH in a
scratch folder, so no agent runs. The Simulator shares the Mac's localhost, so the app reaches it
directly. GPUI draws text without accessibility elements and `simctl` can't tap, so the debug-only
probe (src/probe.rs) does both: the app writes what each frame shows (the screen's id, the words
the checks need, where its buttons are) to Library/test-screen in its data container, and takes
taps, scrolls, typing and pairing codes from Library/test-command there. Every wait is on the
probe file, with a time limit; nothing sleeps for timing.

The script resets the simulator's Keychain (the app keeps its pairing there, and iOS keeps the
Keychain across an uninstall) and reinstalls the app. Screenshots of every screen go to --out.
Any failure stops the walk, saves a screenshot and the last probe frame, and exits non-zero.
"""

import argparse
import importlib.util
import json
import os
import pathlib
import shutil
import subprocess
import sys
import time

REPO = pathlib.Path(__file__).resolve().parents[3]
IOS = REPO / "mobile" / "ios"
APP = "si.loomfox.mobile"

# The Android script's fixture, waits and checks, shared as they are.
_spec = importlib.util.spec_from_file_location("android_screens", REPO / "mobile/android/ci/screens.py")
android = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(android)
Failed, log, with_part, free_port, WAIT, POLL = android.Failed, android.log, android.with_part, android.free_port, android.WAIT, android.POLL
# What the composer says when no bot would get a post: never right while bots are hired.
NEVER = android.NEVER + ["Loomfox keeps it for the bots"]
RAW, ROOTS = android.RAW, ("needs", "chats", "tasks")


def simctl(*args, check=True):
    result = subprocess.run(["xcrun", "simctl", *args], capture_output=True, text=True)
    if check and result.returncode != 0:
        raise Failed(f"simctl {' '.join(args)}: {result.stderr.strip()}")
    return result.stdout


class Phone(android.Phone):
    """The Android script's Phone, reading and acting through the iOS probe instead of adb."""

    def __init__(self, udid, out):
        self.udid, self.out = udid, out
        self.shots = 0
        self.frame = None
        self.dir = None

    def find_container(self):
        self.dir = pathlib.Path(simctl("get_app_container", self.udid, APP, "data").strip()) / "Library"

    # The probe file.

    def read(self):
        try:
            frame = json.loads((self.dir / "test-screen").read_text())
        except (OSError, ValueError):
            return None
        self.height = frame.get("height", 0)
        for text in frame.get("texts", []):
            for never in NEVER:
                if never in text:
                    self.frame = frame
                    raise Failed(f"{frame['screen']} shows “{text}” while the company has hired bots")
            for raw in RAW:
                if raw in text:
                    self.frame = frame
                    raise Failed(f"{frame['screen']} shows the id “{raw}” where a name belongs: “{text}”")
        self.frame = frame
        return frame

    def wait(self, screen=None, *args, **kwargs):
        """As on Android; besides, a tab's first page has its tab bar in the first frame that
        settles, as after Back (no redraw asked for, and none from a refresh waited for)."""
        frame = super().wait(screen, *args, **kwargs)
        if screen in ROOTS and not self.targets(frame, "tab-"):
            raise Failed(f"{screen} has no tab bar")
        return frame

    @staticmethod
    def targets(frame, spec):
        """As on Android; a disabled button's id ends in ~off and doesn't count."""
        prefix, _, part = spec.partition("*")
        return [target for target in frame["targets"] if target["id"].startswith(prefix) and part in target["id"] and not target["id"].endswith("~off")]

    # Input, through Library/test-command.

    def send(self, *lines):
        """Hands the app commands and waits for it to take them (it removes the file)."""
        part, command = self.dir / ".test-command", self.dir / "test-command"
        part.write_text("".join(line + "\n" for line in lines))
        part.rename(command)
        # The app reads commands on its main thread, which iOS holds while it brings up the first
        # keyboard of a fresh simulator: a fraction of a second on a Mac, past 5 s on a CI runner.
        # A hung app still fails here.
        deadline = time.monotonic() + WAIT
        while command.exists():
            if time.monotonic() > deadline:
                raise Failed(f"the app never took “{lines[0]}”")
            time.sleep(0.05)

    def find(self, prefix, contains=None):
        found = [target for target in self.targets(self.frame, prefix) if contains is None or contains in target["id"]]
        if not found:
            raise Failed(f"no target {prefix}*{contains or ''} on {self.frame['screen']}")
        return found[0]

    def tap(self, prefix, contains=None):
        """Taps the target, scrolling it into view first (up to a few scrolls)."""
        for _ in range(8):
            target = self.find(prefix, contains)
            if target["shown"]:
                self.send(f"tap {target['x']} {target['y']}")
                return target
            # Scrolls the content under the middle of the screen toward the target.
            frame = self.frame
            middle = frame["height"] / 2
            dy = max(-320.0, min(320.0, middle - target["y"]))
            self.send(f"scroll {frame['width'] / 2} {middle} {dy}")
            self.wait_change(frame)
        raise Failed(f"couldn't bring {prefix}{contains or ''} into view")

    def tap_at(self, x, y):
        self.send(f"tap {x} {y}")

    def tap_when(self, target):
        """Has the app tap `target` the moment a frame shows it: within a frame or two, which a
        read from here and a tap from here could not promise."""
        self.send(f"tap-when {target}")

    def back(self):
        self.tap("nav-back")

    def type(self, text):
        self.send(f"type {text}")

    def give_code(self, code):
        self.send(f"code {code}")

    def shot(self, name):
        self.shots += 1
        path = (self.out / f"{self.shots:02d}-{name}.png").resolve()
        simctl("io", self.udid, "screenshot", str(path))
        log(f"  ok  {name}")


class Fixture(android.Fixture):
    """The Android script's fixture computer, with a PATH that holds no agent CLI."""

    def start(self):
        env = dict(os.environ, HOME=str(self.scratch / "home"), LOOMFOX_STATE_DIR=str(self.scratch / "state"), LOOMFOX_COMPUTER_NAME="MacBook Pro", PATH="/usr/bin:/bin")
        self.process = subprocess.Popen([str(self.binary), str(self.scratch), "127.0.0.1", str(self.port)], env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        code = self.process.stdout.readline().strip()
        if not code.startswith("loomfox://pair?"):
            self.stop()
            raise Failed(f"phone_fixture printed no pairing code (exit {self.process.poll()})")
        return code


def pick_simulator(udid):
    if udid:
        return udid
    devices = json.loads(simctl("list", "devices", "--json"))["devices"]
    booted = [(runtime, device) for runtime, each in devices.items() for device in each if device["state"] == "Booted"]
    if len(booted) == 1:
        return booted[0][1]["udid"]
    if booted:
        names = ", ".join(f"{device['name']} ({device['udid']})" for _, device in booted)
        raise Failed(f"several simulators are booted ({names}): pick one with --udid or SIMULATOR")
    phones = [(runtime, device) for runtime, each in devices.items() if "iOS" in runtime for device in each if device.get("isAvailable") and device["name"].startswith("iPhone")]
    if not phones:
        raise Failed("no iPhone simulator is available: add one in Xcode")
    runtime, device = max(phones, key=lambda pair: ([int(part) for part in pair[0].rsplit("iOS-", 1)[-1].split("-") if part.isdigit()], "Pro" in pair[1]["name"]))
    log(f"Booting {device['name']} ({runtime.rsplit('.', 1)[-1]})")
    simctl("boot", device["udid"])
    simctl("bootstatus", device["udid"], "-b")
    return device["udid"]


def build_app():
    """The debug app for the Simulator, bundled as run-simulator.sh does."""
    log("Building the debug app for the Simulator")
    env = dict(os.environ, IPHONEOS_DEPLOYMENT_TARGET="15.0")
    subprocess.run(["cargo", "build", "--locked", "--target", "aarch64-apple-ios-sim"], check=True, cwd=IOS, env=env)
    target = pathlib.Path(os.environ["CARGO_TARGET_DIR"]) if "CARGO_TARGET_DIR" in os.environ else IOS / "target"
    app = target / "Loomfox.app"
    shutil.rmtree(app, ignore_errors=True)
    app.mkdir(parents=True)
    shutil.copy(target / "aarch64-apple-ios-sim/debug/loomfox_ios", app)
    shutil.copy(IOS / "app/Info.plist", app)
    subprocess.run(["codesign", "--force", "--sign", "-", str(app)], check=True, capture_output=True)
    return app


def build_fixture():
    log("Building phone_fixture")
    subprocess.run(["cargo", "build", "--locked", "-p", "loomfox-bridge", "--example", "phone_fixture"], check=True, cwd=REPO)
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target"))
    return target / "debug/examples/phone_fixture"


def walk(phone, code, fixture):
    # Pairing: can't reach, expired, then paired (the code works once, so it goes last).
    log("Pairing")
    phone.wait("pair-scan", texts=["Scan the code on your Mac"], timeout=60.0)
    phone.shot("pair-scan")

    # Nothing listens on port 1.
    phone.give_code(with_part(code, "at", "127.0.0.1%3A1"))
    phone.wait("pair-unreachable", texts=["Can’t reach MacBook Pro", "This phone and MacBook Pro aren’t on the same Wi-Fi"], targets=["try-again", "scan-new"])
    phone.shot("pair-unreachable")
    phone.tap("scan-new")
    phone.wait("pair-scan")

    # The real computer, a token it never showed: it refuses, as for a used or old code.
    real = code.split("token=")[1].split("&")[0]
    wrong = "".join("A" if c != "A" else "B" for c in real)
    phone.give_code(with_part(code, "token", wrong))
    phone.wait("pair-expired", texts=["This code has expired", "work once"], targets=["scan-again"])
    phone.shot("pair-expired")
    phone.tap("scan-again")
    phone.wait("pair-scan")

    # Straight after the wrong code: the computer turns this address away for a second, unread.
    # The app waits that out, and never calls the good code expired.
    phone.give_code(code)
    phone.wait("pair-paired", texts=["Paired with MacBook Pro", "Mira needs you"], targets=["alerts", "not-now"], what="pairing right after a wrong code")
    phone.shot("pair-paired")
    # Not now: Turn on alerts would put iOS's own prompt over every later screen.
    phone.tap("not-now")

    # Needs you: four companies' needs, keyed by computer, kind and company.
    log("Needs you")
    mira, reed, folder, theo = "|command:me/oc:", "|command:me/kitsune:", "|folder:me/kitsune:", "|mail:me/oc:"
    frame = phone.wait(
        "needs",
        texts=["MacBook Pro · 4 waiting", "git push origin task/2-pr-checklist", "npm publish", "Should I add a regression test", "Allow this on MacBook Pro"],
        targets=["need|*" + mira, "need|*" + reed, "need|*" + folder, "need|*" + theo, "approve|*" + mira],
        what="the four needs",
    )
    phone.shot("needs-list")
    ids = [target["id"] for target in frame["targets"]]
    # Mira's git push shows all it does: Approve on the card.
    if not any(id.startswith("approve|") and mira in id for id in ids):
        raise Failed("Mira's command card has no Approve")
    # Reed's npm publish runs outside its project and passes more than its text: Review, never
    # Approve, on the card.
    if any(id.startswith("approve|") and reed in id for id in ids) or not any(id.startswith("review|") and reed in id for id in ids):
        raise Failed("Reed's risky command card offers Approve, or no Review")
    # A folder is Not now here, Allow only on the computer.
    if not any(id.startswith("not-now|") and folder in id for id in ids) or any("allow" in id.lower() and folder in id for id in ids):
        raise Failed("the folder card isn't Not now only")
    if not any(id.startswith("reply|") and theo in id for id in ids):
        raise Failed("Theo's question has no Reply")

    phone.tap("need|", mira)
    phone.wait("need-command", texts=["git push origin task/2-pr-checklist", "Waiting for you"], targets=["approve", "decline"])
    phone.shot("need-command")
    phone.back()
    phone.wait("needs")

    # The risky one: Review opens its page, which says where it runs and all it passes.
    phone.tap("review|", reed)
    phone.wait("need-command", texts=["npm publish", "It runs outside the usual folder", "It passes more than the command"], targets=["decline"])
    phone.shot("need-command-risky")
    phone.back()
    phone.wait("needs")

    phone.tap("need|", folder)
    frame = phone.wait("need-folder", texts=["Nadia", "Open Loomfox on MacBook Pro to give Nadia this folder."], targets=["not-now"])
    if any("allow" in target["id"].lower() for target in frame["targets"]):
        raise Failed("the folder page has an Allow button")
    phone.shot("need-folder")
    phone.back()
    phone.wait("needs")

    phone.tap("need|", theo)
    phone.wait("need-message", texts=["Should I add a regression test", "Add the test first", "Open the PR now, test later", "Theo answers"], targets=["reply-input"])
    phone.shot("need-question")
    phone.back()
    phone.wait("needs")

    # Chats: pick Opensource contribution, then a DM and a channel.
    log("Chats")
    phone.tap("tab-Chats")
    phone.wait("chats", targets=["switch-company"], what="Chats with a company")
    phone.tap("switch-company")
    phone.wait("chats+company-sheet", texts=["Companies", "Opensource contribution", "Kitsune Studio"], targets=["co-*/oc"])
    phone.shot("company-sheet")
    phone.tap("co-", "/oc")
    frame = phone.wait("chats", texts=["Opensource contribution", "Channels", "Direct messages", "Mira"], targets=["channel-general", "channel-contribution", "dm-"], what="Opensource contribution's chats")
    phone.shot("chats-list")

    # Mira's DM row: the one whose name is Mira (bot ids are the fixture's own).
    dms = [target for target in frame["targets"] if target["id"].startswith("dm-")]
    mira_dm = next((target["id"] for target in dms if "mira" in target["id"].lower()), None)
    if mira_dm is None:
        raise Failed(f"no DM row for Mira among {[target['id'] for target in dms]}")
    phone.tap(mira_dm)
    # Mira's proposal: the second task says what it waits for, as Make will bind it.
    phone.wait("thread-dm", texts=["Is the checklist ready for a PR?", "Mira answers", "Draft a note for repos that need a CLA signed", "Waits for: Check CLA status for the 10 shortlisted repos"], targets=["thread-input"])
    phone.shot("chat-dm-proposal")
    phone.tap("thread-input")
    phone.type("Thanks Mira")
    phone.wait("thread-dm", targets=["send"], what="Send to light up")
    phone.tap("send")
    # The fixture keeps the DM but can't start a bot (it has no session host); Mira's stand-in
    # answers.
    phone.wait("thread-dm", texts=["Thanks Mira", "I'll look now and tell you what I find."], what="Mira's stand-in to answer")
    phone.shot("chat-dm")
    phone.back()
    phone.wait("chats")

    # #general lists no members: a post with no @-mention goes to every bot.
    phone.tap("channel-general")
    everyone = "Mira, Nadia, Reed and Theo answer"
    phone.wait("thread-channel", texts=["What’s left before the first PR goes out?", everyone], targets=["thread-input"])
    phone.tap("thread-input")
    phone.type("Status check please")
    phone.wait("thread-channel", texts=[everyone], targets=["send"], what="Send to light up")
    phone.tap("send")
    phone.wait("thread-channel", texts=["Status check please", "4 bots got your message", "On it. I'll post here when it's done."], what="the post to reach all four bots")
    phone.shot("chat-channel")
    phone.back()
    phone.wait("chats")

    phone.tap("channel-contribution")
    frame = phone.wait("thread-channel", texts=["biome#7814 first", " answer"])
    line = next(text for text in frame["texts"] if text.endswith(" answer"))
    if "Reed" not in line or "Theo" not in line:
        raise Failed(f"#contribution's composer says “{line}”, not Reed and Theo")
    phone.back()
    phone.wait("chats")

    # Tasks.
    log("Tasks")
    phone.tap("tab-Tasks")
    phone.wait("tasks", texts=["Doing", "Review", "Done", "Write a PR-readiness checklist", "Fix biome#7814"], targets=["task-"])
    phone.shot("tasks-list")

    def task_id(title):
        line = next(text for text in phone.frame["texts"] if text.endswith(" " + title))
        return line[: -len(title) - 1]

    checklist = task_id("Write a PR-readiness checklist")
    biome = task_id("Fix biome#7814")
    phone.tap(f"task-{checklist}")
    phone.wait("task", texts=[f"{checklist} Write a PR-readiness checklist", "Bots on it", "Mira", "Reed"], targets=["task-channel", "nav-back"])
    phone.shot("task-detail")

    # The task's channel, its task row and its menu.
    log("Task channels")
    phone.tap("task-channel")
    frame = phone.wait("thread-channel", texts=["Anything left before this can ship?", f"This channel is for {checklist}", " answer"], targets=["channel-task", "channel-more"])
    line = next(text for text in frame["texts"] if text.endswith(" answer"))
    if "Mira" not in line or "Reed" not in line:
        raise Failed(f"the task channel's composer says “{line}”, not Mira and Reed")
    phone.shot("task-channel")
    phone.tap("channel-more")
    phone.wait("thread-channel+channel-menu", texts=[f"Open {checklist}", "Members:", "Archive channel"], targets=[f"action-Open {checklist}", "action-Archive channel", "action-Cancel"])
    phone.shot("task-channel-menu")
    phone.tap("action-Cancel")
    phone.wait("thread-channel")
    phone.back()
    phone.wait("task")
    phone.back()
    phone.wait("tasks")

    # A task with no channel offers to make one, named for its bot.
    phone.tap(f"task-{biome}")
    phone.wait("task", texts=[f"{biome} Fix biome#7814"], targets=["make-channel"])
    phone.tap("make-channel")
    phone.wait("task+make-channel", texts=["Make a channel", "Posts with no @-mention go to Theo"], targets=["make-channel-go", "close-make"])
    phone.shot("task-make-channel")
    phone.tap("close-make")
    phone.wait("task")
    phone.back()
    phone.wait("tasks")

    # Task controls: a tap as the page appears does nothing; after that the status moves it.
    log("Task controls")
    phone.wait("tasks", texts=["List repos that need a CLA", "Tidy the README"])
    cla = task_id("List repos that need a CLA")
    tidy = task_id("Tidy the README")
    phone.tap(f"task-{cla}")
    phone.wait("task", texts=[f"{cla} List repos that need a CLA", "Start Mira", "Discarding, and approving work that merges, happen on a computer."], targets=["task-status", "start"])
    phone.shot("task-controls")
    phone.back()
    phone.wait("tasks")
    # Open it again with the app set to tap the status the moment it is drawn.
    phone.tap_when("task-status")
    phone.tap(f"task-{cla}")
    phone.wait("task", targets=["task-status"])
    phone.stays("task", 1.5, "a tap on the status as the page appeared")
    phone.tap("task-status")
    phone.wait("task+task-status", texts=[f"Move {cla}", "Doing", "In review", "Done"], targets=["action-In review", "action-Doing", "action-Done"])
    if phone.targets(phone.frame, "action-To do"):
        raise Failed("the picker offers the status the task already has")
    phone.shot("task-status-picker")
    phone.tap("action-In review")
    phone.wait("task", texts=["Moved to In review."], what="the move to In review")
    phone.shot("task-moved")
    phone.back()
    phone.wait("tasks")

    # A brief that hides a character shows its code, and offers no Start.
    phone.tap(f"task-{tidy}")
    frame = phone.wait("task", texts=[f"{tidy} Tidy the README", "Tidy it up⟨U+202E⟩", "Start it on your computer."], targets=["task-status"])
    if phone.targets(frame, "start"):
        raise Failed("a task whose words hide characters offers Start")
    phone.shot("task-hidden")
    phone.back()
    phone.wait("tasks")

    # Archived channels, from Chats, and deleting one (cancelled).
    phone.tap("tab-Chats")
    phone.wait("chats", targets=["archived"])
    phone.tap("archived")
    phone.wait("archived", texts=["launch-week", "Archived "], targets=["delete-launch-week"])
    phone.shot("archived")
    phone.tap("delete-launch-week")
    phone.wait("archived+delete-dialog", texts=["Delete #launch-week?", "erased for good"], targets=["alert-Delete for good", "alert-Cancel"])
    phone.shot("archived-delete")
    phone.tap("alert-Cancel")
    phone.wait("archived", texts=["launch-week"])
    phone.back()
    phone.wait("chats")

    # Settings. It covers the page and takes every touch inside it: a tap where #general's row
    # is under it, then Sign out and Done, leave Chats as it was.
    log("Settings")
    under = phone.find("channel-general")
    phone.tap("settings")
    phone.wait("settings", texts=["MacBook Pro", "Connected over Wi-Fi or Tailscale", "Alerts when a bot needs you", "Sign out this phone"], targets=["alerts-off", "sign-out", "done"])
    phone.shot("settings")
    phone.tap_at(under["x"], under["y"])
    phone.stays("settings", 1.5, "a tap inside Settings")
    phone.tap("sign-out")
    phone.wait("settings+sign-out-dialog", texts=["Sign out this phone?", "MacBook Pro forgets this phone."], targets=["alert-Cancel", "alert-Sign out"])
    phone.shot("settings-sign-out")
    phone.tap("alert-Cancel")
    phone.wait("settings")
    phone.tap("done")
    frame = phone.wait(gone=["Alerts when a bot needs you"], what="Settings to close")
    if frame["screen"] != "chats":
        raise Failed(f"a tap inside Settings reached the page under it: {frame['screen']} opened")

    # Offline: the computer goes away, so nothing answers at all.
    log("Offline")
    phone.tap("tab-Needs")
    phone.wait("needs", texts=["MacBook Pro · "])
    fixture.stop()
    phone.wait("needs", texts=["Can’t reach MacBook Pro", "Your bots keep working there"], targets=["try-again"], timeout=40.0, what="the offline state")
    titles = phone.frame["texts"].count("Needs you")
    if titles != 1:
        raise Failed(f"the offline page shows its title {titles} times, not once")
    phone.shot("offline")
    fixture.start()
    phone.tap("try-again")
    phone.wait("needs", texts=["MacBook Pro · ", "npm publish"], timeout=40.0, what="the computer to come back")
    phone.shot("back-online")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--app", help="the debug Loomfox.app for the Simulator; built when left out")
    parser.add_argument("--fixture", help="the phone_fixture binary; built when left out")
    parser.add_argument("--out", default=str(IOS / "ci/out"), help="where screenshots go")
    parser.add_argument("--udid", default=os.environ.get("SIMULATOR"), help="the simulator; the booted one when left out")
    parser.add_argument("--port", type=int, help="the fixture's port; a free one when left out")
    args = parser.parse_args()

    out = pathlib.Path(args.out).resolve()
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    started = time.monotonic()
    try:
        udid = pick_simulator(args.udid)
    except Failed as error:
        log(f"FAILED: {error}")
        return 1
    app = pathlib.Path(args.app) if args.app else build_app()
    binary = pathlib.Path(args.fixture) if args.fixture else build_fixture()
    port = args.port or free_port()

    fixture = Fixture(binary, port)
    code = fixture.start()
    phone = Phone(udid, out)
    try:
        # A fresh install with nothing kept: the Keychain outlives an uninstall.
        simctl("terminate", udid, APP, check=False)
        simctl("uninstall", udid, APP, check=False)
        simctl("keychain", udid, "reset")
        simctl("install", udid, str(app))
        # The Simulator has no camera, but asking would still put iOS's prompt over the screen.
        simctl("privacy", udid, "grant", "camera", APP, check=False)
        simctl("launch", udid, APP)
        phone.find_container()
        walk(phone, code, fixture)
        log(f"All screens passed in {time.monotonic() - started:.0f}s. Screenshots: {out}")
        return 0
    except Failed as error:
        log(f"FAILED: {error}")
        try:
            (out / "failed-frame.json").write_text(json.dumps(phone.frame, indent=2, ensure_ascii=False))
            simctl("io", udid, "screenshot", str(out / "failed.png"), check=False)
        except OSError:
            pass
        if phone.frame:
            log("Last frame: " + json.dumps({key: phone.frame[key] for key in ("screen", "texts")}, ensure_ascii=False))
        return 1
    finally:
        simctl("terminate", udid, APP, check=False)
        fixture.remove()


if __name__ == "__main__":
    sys.exit(main())
