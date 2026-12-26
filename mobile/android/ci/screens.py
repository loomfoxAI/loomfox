#!/usr/bin/env python3
"""Walks the Android app's v1 screens in an emulator, against the made-up fixture computer.

    python3 mobile/android/ci/screens.py [--apk APK] [--fixture BIN] [--out DIR] [--port N]

With no --apk it builds the debug APK for the emulator's ABI (mobile/android/build.sh), and with
no --fixture it builds `phone_fixture` (crates/loomfox-bridge/examples). It needs one booted
emulator or device (or ANDROID_SERIAL naming one), adb on PATH, and nothing else running the app.

The fixture serves four made-up companies with HOME and LOOMFOX_STATE_DIR in a scratch folder.
No agent runs. The app is reached over `adb reverse`, and pairs through the debug-only code
file (scan.rs). GPUI draws text without accessibility nodes, so the screens are read from the
debug-only probe file instead (src/probe.rs): the screen's id, the words it shows and where its
buttons are. Every wait is on that file, with a time limit; nothing sleeps for timing.

Screenshots of every screen go to --out. Any failure stops the walk, saves a screenshot and the
last probe frame, and exits non-zero.
"""

import argparse
import json
import os
import pathlib
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

APP = "si.loomfox.mobile"
ACTIVITY = f"{APP}/dev.gpui.mobile.GpuiInputActivity"
REPO = pathlib.Path(__file__).resolve().parents[3]
ANDROID = REPO / "mobile" / "android"
# A screen change lands within one refresh (4 s) and a reply to a post within two.
WAIT = 25.0
# How often the probe file is read while waiting.
POLL = 0.25
# Rules from the product that hold on every screen with hired bots. The fixture writes nothing
# a bot could have forged, so an unverified author means the computer lost track of its own.
NEVER = ["Nobody answers", "Unverified note"]
# Ids that must never show where a name belongs: a note from Loomfox is a note line.
RAW = ["loomfox:note", "loomfox:unverified"]
BOTS = ["Mira", "Nadia", "Reed", "Theo"]


class Failed(Exception):
    pass


def log(text):
    print(text, flush=True)


def adb(*args, input=None, check=True):
    result = subprocess.run(["adb", *args], input=input, capture_output=True)
    if check and result.returncode != 0:
        raise Failed(f"adb {' '.join(args)}: {result.stderr.decode(errors='replace').strip()}")
    return result.stdout


def shell(command, check=True):
    return adb("shell", command, check=check).decode(errors="replace")


def close_system_dialog():
    """Closes an Android dialog over the app, such as "Pixel Launcher isn't responding": a cold
    CI emulator (a snapshot just made) can show one for another app, and it takes every tap
    meant for ours. Back closes it, and only when the focus is that dialog, so the app never
    gets the Back. True when there was one."""
    focus = [line for line in shell("dumpsys window", check=False).splitlines() if "mCurrentFocus" in line]
    if not any(word in line for line in focus for word in ("Not Responding", "isn't responding", "has stopped", "keeps stopping")):
        return False
    log(f"  closing an Android dialog over the app: {focus[0].strip()}")
    shell("input keyevent KEYCODE_BACK", check=False)
    time.sleep(1.0)
    return True


class Phone:
    def __init__(self, out):
        self.out = out
        self.shots = 0
        self.frame = None
        size = shell("wm size").strip().splitlines()[-1].split(":")[-1].strip()
        self.width, self.height = (int(part) for part in size.split("x"))

    # The probe file.

    def read(self):
        raw = adb("exec-out", "run-as", APP, "cat", "files/test-screen", check=False)
        try:
            frame = json.loads(raw)
        except ValueError:
            return None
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

    def wait(self, screen=None, texts=(), targets=(), gone=(), timeout=WAIT, what=None):
        """Waits until the screen is `screen`, shows every text in `texts` (each a substring of
        some line), has a target starting with each of `targets`, shows none of `gone`, and
        has stopped changing (two reads in a row with the same frame)."""
        deadline = time.monotonic() + timeout
        last = None
        while True:
            frame = self.read()
            if frame and self.matches(frame, screen, texts, targets, gone):
                if last is not None and last == frame:
                    return frame
                last = frame
            else:
                last = None
            if time.monotonic() > deadline:
                missing = []
                if frame:
                    if screen and frame["screen"] != screen:
                        missing.append(f"screen {frame['screen']}, not {screen}")
                    elif screen and (frame.get("overlays", 0) > 0) != ("+" in screen):
                        missing.append(f"{frame.get('overlays', 0)} sheets or dialogs drawn")
                    if frame.get("moving", 0) > 0:
                        missing.append("a sheet or dialog still moving")
                    missing += [f"no “{text}”" for text in texts if not self.has_text(frame, text)]
                    missing += [f"no target {target}*" for target in targets if not self.targets(frame, target)]
                    missing += [f"still “{text}”" for text in gone if self.has_text(frame, text)]
                raise Failed(f"waiting for {what or screen}: " + ("; ".join(missing) or "no probe file"))
            time.sleep(POLL)

    @staticmethod
    def has_text(frame, text):
        return any(text in line for line in frame["texts"])

    @staticmethod
    def targets(frame, spec):
        """Targets whose id starts with `spec`; `prefix*part` also needs `part` in the id."""
        prefix, _, part = spec.partition("*")
        return [target for target in frame["targets"] if target["id"].startswith(prefix) and part in target["id"]]

    def matches(self, frame, screen, texts, targets, gone):
        # A sheet or dialog still sliding away covers the page: a screen without one waits for
        # it to go, so a tap lands on the page.
        overlaid = frame.get("overlays", 0) > 0
        # Two reads can match while the emulator is slow to draw the next frame of a sheet still
        # sliding up, so what the sheet holds is only where the probe says once it reports resting.
        if frame.get("moving", 0) > 0:
            return False
        return (
            (screen is None or (frame["screen"] == screen and overlaid == ("+" in screen)))
            and all(self.has_text(frame, text) for text in texts)
            and all(self.targets(frame, target) for target in targets)
            and not any(self.has_text(frame, text) for text in gone)
        )

    # Input.

    def find(self, prefix, contains=None):
        found = [target for target in self.targets(self.frame, prefix) if contains is None or contains in target["id"]]
        if not found:
            raise Failed(f"no target {prefix}*{contains or ''} on {self.frame['screen']}")
        return found[0]

    def tap(self, prefix, contains=None):
        """Taps the target, scrolling it into view first (up to a few swipes)."""
        for _ in range(6):
            target = self.find(prefix, contains)
            # Clear of the status bar at the top, and of the tab bar (or the gesture bar) at the
            # bottom: the list scrolls under them.
            # A sheet covers the tab bar, and is never swiped: a swipe that starts on the dimmed
            # page closes it. Its rows come into view as it finishes sliding up.
            sheet = self.frame.get("overlays", 0) > 0
            tabs = [tab["y"] - tab["h"] // 2 for tab in self.targets(self.frame, "tab-")]
            bottom = min(tabs) if tabs and not sheet and not prefix.startswith("tab-") else self.height - 60
            if 120 < target["y"] < bottom:
                before = self.frame
                shell(f"input tap {target['x']} {target['y']}")
                self.retap_if_ignored(before, target)
                return target
            frame = self.frame
            if sheet:
                self.wait_change(frame)
                continue
            up = target["y"] >= bottom
            a, b = (int(self.height * 0.70), int(self.height * 0.35)) if up else (int(self.height * 0.35), int(self.height * 0.70))
            shell(f"input swipe {self.width // 2} {a} {self.width // 2} {b} 300")
            self.wait_change(frame)
        raise Failed(f"couldn't bring {prefix}{contains or ''} into view")

    def retap_if_ignored(self, before, target, seconds=3.0):
        """Taps `target` once more if the first tap left the probe file untouched. The emulator
        sometimes drops a tap (GPUI's touch recogniser can spend one on a fling it thinks is still
        coasting), and every tap here changes the screen at once: a sheet starts to close, a page
        to open, a field to take focus. A frame that stays the same for `seconds` (its `seq`
        counts the writes) means the tap never landed, so tapping again cannot do it twice.
        Logged, so CI shows how often it happens."""
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            frame = self.read()
            if frame and frame.get("seq") != before.get("seq"):
                return
            time.sleep(POLL)
        log(f"  the tap on {target['id']} changed nothing in {seconds:.0f}s: tapping again")
        close_system_dialog()
        shell(f"input tap {target['x']} {target['y']}")

    def wait_change(self, before, timeout=5.0):
        """Waits for the frame to differ from `before`, then for it to stop changing."""
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            frame = self.read()
            if frame and frame != before:
                break
            time.sleep(POLL)
        self.wait(timeout=timeout, what="the screen to settle")

    def stays(self, screen, seconds, what):
        """Fails if the screen is ever other than `screen` (sheets included) within `seconds`:
        for checking a tap did nothing. A bounded watch, not a sleep for timing."""
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            frame = self.read()
            if frame and not self.matches(frame, screen, (), (), ()):
                raise Failed(f"{what}: the screen became {frame['screen']} ({frame.get('overlays', 0)} sheets)")
            time.sleep(POLL)

    def tap_when(self, target, x, y):
        """Starts a watch on the phone itself that taps (x, y) the moment the probe file shows
        `target`: a tap within a frame or two of it appearing, which a read from here and a tap
        from here could not promise. Returns the process; wait on it after acting."""
        script = (
            f"until run-as {APP} cat files/test-screen 2>/dev/null | grep -q '\"id\":\"{target}\"'; do :; done; "
            f"cmd input tap {x} {y}"
        )
        return subprocess.Popen(["adb", "shell", script], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def tap_at(self, x, y):
        shell(f"input tap {x} {y}")

    def back(self):
        shell("input keyevent KEYCODE_BACK")

    def back_to(self, screen):
        """Back until `screen`. With a field being typed in, Android's keyboard takes the first
        Back and the field the second."""
        for _ in range(4):
            self.back()
            try:
                return self.wait(screen, timeout=4.0)
            except Failed:
                continue
        raise Failed(f"Back didn't reach {screen}; on {self.frame and self.frame['screen']}")

    def type(self, text):
        # `input text` takes %s for a space.
        shell("input text " + text.replace(" ", "%s"))

    def give_code(self, code):
        adb("shell", f"run-as {APP} sh -c 'cat > files/.code && mv files/.code files/test-pair-code'", input=code.encode())

    def shot(self, name):
        self.shots += 1
        path = self.out / f"{self.shots:02d}-{name}.png"
        path.write_bytes(adb("exec-out", "screencap", "-p"))
        log(f"  ok  {name}")


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def device_abi():
    return shell("getprop ro.product.cpu.abi").strip()


def build_apk():
    abi = device_abi()
    log(f"Building the debug APK for {abi}")
    subprocess.run([str(ANDROID / "build.sh")], check=True, env=dict(os.environ, ANDROID_ABI=abi))
    return ANDROID / "gradle/app/build/outputs/apk/debug/app-debug.apk"


def build_fixture():
    log("Building phone_fixture")
    subprocess.run(["cargo", "build", "--locked", "-p", "loomfox-bridge", "--example", "phone_fixture"], check=True, cwd=REPO)
    target = pathlib.Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target"))
    return target / "debug/examples/phone_fixture"


class Fixture:
    """The made-up computer: `phone_fixture` in a scratch folder, which keeps its companies and
    the phones it paired across a stop and start."""

    def __init__(self, binary, port):
        self.binary, self.port = binary, port
        self.scratch = pathlib.Path(tempfile.mkdtemp(prefix="loomfox-screens-")).resolve()
        for folder in ("home", "state"):
            (self.scratch / folder).mkdir()
        self.process = None

    def start(self):
        env = dict(os.environ, HOME=str(self.scratch / "home"), LOOMFOX_STATE_DIR=str(self.scratch / "state"), LOOMFOX_COMPUTER_NAME="MacBook Pro")
        self.process = subprocess.Popen([str(self.binary), str(self.scratch), "127.0.0.1", str(self.port)], env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        # The pairing code is the fixture's only line on stdout, printed once it listens.
        code = self.process.stdout.readline().strip()
        if not code.startswith("loomfox://pair?"):
            self.stop()
            raise Failed(f"phone_fixture printed no pairing code (exit {self.process.poll()})")
        return code

    def stop(self):
        if self.process and self.process.poll() is None:
            self.process.send_signal(signal.SIGTERM)
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()

    def remove(self):
        self.stop()
        shutil.rmtree(self.scratch, ignore_errors=True)


def with_part(code, name, value):
    query = code.split("?", 1)[1].split("&")
    return code.split("?", 1)[0] + "?" + "&".join(f"{name}={value}" if part.startswith(name + "=") else part for part in query)


def walk(phone, code, fixture):
    port = fixture.port
    # Pairing: can't reach, expired, then paired (the code works once, so it goes last).
    log("Pairing")
    # The first launch of a debug build on a cold CI emulator can take well past WAIT.
    try:
        phone.wait("pair-scan", texts=["Scan the code on your computer"], timeout=30.0)
    except Failed:
        if phone.frame:
            raise
        # No probe file at all: the app died or never drew (a first launch can be thrown out and
        # started again in the same process, which the app doesn't survive). Start it once more.
        log("The app never drew: starting it again")
        shell(f"am force-stop {APP}")
        adb("shell", "am", "start", "-W", "-n", ACTIVITY)
        phone.wait("pair-scan", texts=["Scan the code on your computer"], timeout=90.0)
    phone.shot("pair-scan")

    # Nothing listens on the emulator's port 1.
    phone.give_code(with_part(code, "at", "127.0.0.1%3A1"))
    phone.wait("pair-unreachable", texts=["Can’t reach MacBook Pro", "aren’t on the same Wi-Fi"], targets=["try-again", "scan-new"])
    phone.shot("pair-unreachable")
    phone.tap("scan-new")
    phone.wait("pair-scan")

    # The real computer, a token it never showed: it refuses, as for a used or old code.
    token = with_part(code, "token", "").split("token=")[1].split("&")[0]
    real = code.split("token=")[1].split("&")[0]
    wrong = "".join("A" if c != "A" else "B" for c in real)
    assert token == "" and len(wrong) == len(real)
    phone.give_code(with_part(code, "token", wrong))
    phone.wait("pair-expired", texts=["This code has expired", "work once"], targets=["scan-again"])
    phone.shot("pair-expired")
    phone.tap("scan-again")
    phone.wait("pair-scan")

    phone.give_code(code)
    phone.wait("pair-paired", texts=["Paired with MacBook Pro", "Mira needs you"], targets=["alerts", "not-now"])
    phone.shot("pair-paired")
    phone.tap("alerts")

    # Needs you: four companies, four needs.
    log("Needs you")
    # Needs are keyed by company (`me/oc`) and kind.
    mira, reed, folder, theo = "/oc/command/", "/kitsune/command/", "/kitsune/folder/", "/oc/mail/"
    frame = phone.wait(
        "needs",
        texts=["Connected to MacBook Pro", "git push origin task/2-pr-checklist", "npm publish", "Should I add a regression test", "Allow this on MacBook Pro"],
        targets=["card-*" + mira, "card-*" + reed, "card-*" + folder, "card-*" + theo],
        what="the four needs",
    )
    phone.shot("needs-list")
    ids = [target["id"] for target in frame["targets"]]
    # Mira's git push shows all it does: Approve on the card.
    if not any(id.startswith("approve-") and mira in id for id in ids):
        raise Failed("Mira's command card has no Approve")
    # Reed's npm publish runs outside its project and does more than its text: Review, never
    # Approve, on the card.
    if any(id.startswith("approve-") and reed in id for id in ids) or not any(id.startswith("review-") and reed in id for id in ids):
        raise Failed("Reed's risky command card offers Approve, or no Review")
    # A folder is Not now here, Allow only on the computer.
    if not any(id.startswith("notnow-") and folder in id for id in ids) or any("allow" in id.lower() and folder in id for id in ids):
        raise Failed("the folder card isn't Not now only")
    if not any(id.startswith("reply-") and theo in id for id in ids):
        raise Failed("Theo's question has no Reply")

    phone.tap("card-", mira)
    phone.wait("need-command", texts=["git push origin task/2-pr-checklist", "Waiting for you"], targets=["approve", "decline"])
    phone.shot("need-command")
    phone.back()
    phone.wait("needs")

    phone.tap("card-", reed)
    frame = phone.wait("need-command", texts=["npm publish", "Runs outside its project folder"], targets=["decline"])
    phone.shot("need-command-risky")
    phone.back()
    phone.wait("needs")

    phone.tap("card-", folder)
    frame = phone.wait("need-folder", texts=["Nadia"])
    if any("allow" in target["id"].lower() for target in frame["targets"]):
        raise Failed("the folder page has an Allow button")
    phone.shot("need-folder")
    phone.back()
    phone.wait("needs")

    phone.tap("card-", theo)
    phone.wait("need-message", texts=["Should I add a regression test", "Add the test first", "Open the PR now, test later"])
    phone.shot("need-question")
    phone.back()
    phone.wait("needs")

    # Chats: pick Opensource contribution, then a DM and a channel.
    log("Chats")
    phone.tap("tab-Chats")
    phone.wait("chats", targets=["company-pill"], what="Chats with a company")
    phone.tap("company-pill")
    phone.wait("chats+company-sheet", texts=["Companies", "Opensource contribution", "Kitsune Studio"], targets=["co-*/oc"])
    phone.shot("company-sheet")
    phone.tap("co-", "/oc")
    phone.wait("chats", texts=["Opensource contribution", "Channels", "Direct messages"], targets=["ch-general", "ch-contribution", "dm-mira"], what="Opensource contribution's chats")
    phone.shot("chats-list")

    phone.tap("dm-mira")
    # Mira's proposal: the second task says what it waits for, as Make will bind it.
    phone.wait("thread-dm", texts=["Is the checklist ready for a PR?", "Mira answers", "Draft a note for repos that need a CLA signed", "Waits for: Check CLA status for the 10 shortlisted repos"], targets=["thread-input"])
    phone.shot("chat-dm-proposal")
    phone.tap("thread-input")
    phone.type("Thanks Mira")
    phone.wait("thread-dm", targets=["thread-send"], what="Send to light up")
    phone.tap("thread-send")
    # The fixture keeps the DM but can't start a bot (it has no session host), so the phone
    # may also show why; Mira's stand-in answers either way.
    phone.wait("thread-dm", texts=["Thanks Mira", "I'll look now and tell you what I find."], what="Mira's stand-in to answer")
    phone.shot("chat-dm")
    # The on-screen back: after typing, Android's Back goes to the text field (see README).
    phone.tap("thread-back")
    phone.wait("chats")

    # #general lists no members: a post with no @-mention goes to every bot.
    phone.tap("ch-general")
    everyone = "Mira, Nadia, Reed and Theo answer"
    phone.wait("thread-channel", texts=["What’s left before the first PR goes out?", everyone], targets=["thread-input"])
    phone.tap("thread-input")
    phone.type("Status check please")
    phone.wait("thread-channel", texts=[everyone], targets=["thread-send"], what="Send to light up")
    phone.tap("thread-send")
    phone.wait("thread-channel", texts=["Status check please", "4 bots got your message", "On it. I'll post here when it's done."], what="the post to reach all four bots")
    phone.shot("chat-channel")
    phone.tap("thread-back")
    phone.wait("chats")

    phone.tap("ch-contribution")
    frame = phone.wait("thread-channel", texts=["biome#7814 first", " answer"])
    line = next(text for text in frame["texts"] if text.endswith(" answer"))
    if "Reed" not in line or "Theo" not in line:
        raise Failed(f"#contribution's composer says “{line}”, not Reed and Theo")
    phone.tap("thread-back")
    phone.wait("chats")

    # Tasks.
    log("Tasks")
    phone.tap("tab-Tasks")
    frame = phone.wait("tasks", texts=["Doing", "Review", "Done", "Write a PR-readiness checklist", "Fix biome#7814"], targets=["task-"])
    phone.shot("tasks-list")

    def task_id(title):
        line = next(text for text in phone.frame["texts"] if text.endswith(" " + title))
        return line[: -len(title) - 1]

    checklist = task_id("Write a PR-readiness checklist")
    biome = task_id("Fix biome#7814")
    phone.tap(f"task-forge-{checklist}")
    phone.wait("task", texts=[f"{checklist} Write a PR-readiness checklist", "Bots on it", "Mira", "Reed"], targets=["task-channel", "task-back"])
    phone.shot("task-detail")

    # The task's channel, its task row and its menu.
    log("Task channels")
    phone.tap("task-channel")
    frame = phone.wait("thread-channel", texts=["Anything left before this can ship?", checklist, " answer"], targets=["channel-task"])
    line = next(text for text in frame["texts"] if text.endswith(" answer"))
    if "Mira" not in line or "Reed" not in line:
        raise Failed(f"the task channel's composer says “{line}”, not Mira and Reed")
    phone.shot("task-channel")
    phone.tap("channel-menu")
    phone.wait("thread-channel+channel-menu", texts=[f"Open {checklist}", "Members", "Archive channel"], targets=["menu-task", "menu-members"])
    phone.shot("task-channel-menu")
    phone.tap_at(phone.width // 2, phone.height // 8)
    phone.wait("thread-channel")
    phone.tap("thread-back")
    phone.wait("task")
    phone.tap("task-back")
    phone.wait("tasks")

    # A task with no channel offers to make one, named for its bot.
    phone.tap(f"task-forge-{biome}")
    phone.wait("task", texts=[f"{biome} Fix biome#7814"], targets=["make-a-channel"])
    phone.tap("make-a-channel")
    phone.wait("task+make-channel", texts=["Make a channel", "Posts with no @-mention go to Theo"], targets=["make-channel-go"])
    phone.shot("task-make-channel")
    # The sheet's name field has the keyboard: a tap on the dimmed page above closes the sheet.
    phone.tap_at(phone.width // 2, phone.height // 8)
    phone.wait("task")
    phone.tap("task-back")
    phone.wait("tasks")

    # Task controls: a tap as the page appears does nothing; after that the status moves it.
    log("Task controls")
    phone.wait("tasks", texts=["List repos that need a CLA", "Tidy the README"])
    cla = task_id("List repos that need a CLA")
    tidy = task_id("Tidy the README")
    phone.tap(f"task-forge-{cla}")
    phone.wait("task", texts=[f"{cla} List repos that need a CLA", "Start Mira", "Discarding, and approving work that merges, happen on a computer."], targets=["task-status", "task-start"])
    status = phone.find("task-status")
    phone.shot("task-controls")
    phone.tap("task-back")
    phone.wait("tasks")
    # Open it again with a watch on the phone that taps the status as soon as it is drawn.
    watch = phone.tap_when("task-status", status["x"], status["y"])
    try:
        phone.tap(f"task-forge-{cla}")
        watch.wait(timeout=WAIT)
    except subprocess.TimeoutExpired:
        watch.kill()
        raise Failed("the status never showed on the task page")
    phone.stays("task", 1.5, "a tap on the status as the page appeared")
    phone.tap("task-status")
    phone.wait("task+task-status", texts=[f"Move {cla}", "To do", "Doing", "In review", "Done"], targets=["move-review", "move-doing", "move-done"])
    if phone.targets(phone.frame, "move-todo"):
        raise Failed("the picker offers the status the task already has")
    phone.shot("task-status-picker")
    phone.tap("move-review")
    phone.wait("task", texts=["Moved to In review."], what="the move to In review")
    phone.shot("task-moved")
    phone.tap("task-back")
    phone.wait("tasks")

    # A brief that hides a character shows its code, and offers no Start.
    phone.tap(f"task-forge-{tidy}")
    frame = phone.wait("task", texts=[f"{tidy} Tidy the README", "Tidy it up⟨U+202E⟩", "Start it on your computer."], targets=["task-status"])
    if phone.targets(frame, "task-start"):
        raise Failed("a task whose words hide characters offers Start")
    phone.shot("task-hidden")
    phone.tap("task-back")
    phone.wait("tasks")

    # Archived channels, from Chats.
    phone.tap("tab-Chats")
    phone.wait("chats", targets=["archived"])
    phone.tap("archived")
    phone.wait("archived", texts=["launch-week", "Archived "], targets=["delete-launch-week"])
    phone.shot("archived")
    phone.tap("archived-back")
    phone.wait("chats")

    # Settings.
    log("Settings")
    phone.tap("settings")
    phone.wait("settings", texts=["MacBook Pro", "Connected on this network", "Alerts when a bot needs you", "Sign out this phone"], targets=["alerts-on", "sign-out"])
    phone.shot("settings")
    phone.tap("sign-out")
    phone.wait("settings+sign-out-dialog", texts=["Sign out this phone?", "The computer forgets this phone."])
    phone.shot("settings-sign-out")
    phone.tap("dialog-action", contains="Cancel")
    phone.wait("settings")
    phone.tap("settings-back")
    phone.wait("chats")

    # Offline: the computer goes away, and so does the way to it, so nothing answers at all.
    log("Offline")
    phone.tap("tab-Needs")
    phone.wait("needs", texts=["Connected to MacBook Pro"])
    fixture.stop()
    adb("reverse", "--remove", f"tcp:{port}")
    phone.wait("needs", texts=["Can’t reach MacBook Pro", "Your bots keep working on MacBook Pro"], targets=["try-again"], what="the offline state")
    phone.shot("offline")
    fixture.start()
    adb("reverse", f"tcp:{port}", f"tcp:{port}")
    phone.tap("try-again")
    phone.wait("needs", texts=["Connected to MacBook Pro", "npm publish"], what="the computer to come back")
    phone.shot("back-online")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--apk", help="the debug APK; built for the emulator's ABI when left out")
    parser.add_argument("--fixture", help="the phone_fixture binary; built when left out")
    parser.add_argument("--out", default=str(REPO / "mobile/android/ci/out"), help="where screenshots go")
    parser.add_argument("--port", type=int, help="the fixture's port; a free one when left out")
    args = parser.parse_args()

    out = pathlib.Path(args.out)
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    # Tells CI the emulator came up and the walk began: from here a failure is never retried.
    (out / "started").write_text("1")
    adb("wait-for-device")
    if shell("getprop sys.boot_completed").strip() != "1":
        raise Failed("the emulator hasn't finished booting")
    apk = pathlib.Path(args.apk) if args.apk else build_apk()
    binary = pathlib.Path(args.fixture) if args.fixture else build_fixture()
    port = args.port or free_port()

    fixture = Fixture(binary, port)
    code = fixture.start()
    phone = Phone(out)
    started = time.monotonic()
    try:
        # A fresh install, with the camera and alerts already allowed (-g), so no Android prompt.
        adb("uninstall", APP, check=False)
        adb("install", "-r", "-g", str(apk))
        adb("reverse", f"tcp:{port}", f"tcp:{port}")
        shell("settings put global window_animation_scale 0", check=False)
        # No "… isn't responding" dialogs for other apps (a cold emulator's launcher): they cover
        # the app and take its taps. close_system_dialog() handles one shown before this.
        shell("settings put global hide_error_dialogs 1", check=False)
        adb("shell", "am", "start", "-W", "-n", ACTIVITY)
        walk(phone, code, fixture)
        log(f"All screens passed in {time.monotonic() - started:.0f}s. Screenshots: {out}")
        return 0
    except Failed as error:
        log(f"FAILED: {error}")
        try:
            (out / "failed-frame.json").write_text(json.dumps(phone.frame, indent=2, ensure_ascii=False))
            (out / "failed.png").write_bytes(adb("exec-out", "screencap", "-p"))
            (out / "logcat.txt").write_bytes(adb("logcat", "-d", "loomfox:*", "AndroidRuntime:E", "*:S", check=False))
        except Failed:
            pass
        if phone.frame:
            log("Last frame: " + json.dumps({key: phone.frame[key] for key in ("screen", "texts")}, ensure_ascii=False))
        return 1
    finally:
        adb("reverse", "--remove", f"tcp:{port}", check=False)
        fixture.remove()


if __name__ == "__main__":
    sys.exit(main())
