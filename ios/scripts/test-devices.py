#!/usr/bin/env python3
"""Connects the app in a simulator to a real `knode` and `knode-cloud` with the code, end to end.

Usage: test-devices.py <knode> <knode-cloud> <simulator id> <folder for the screenshots> [xcodebuild arguments]

It runs both in a folder of its own, with nothing of this Mac's Knode, answers in the terminal as a
person does, once the number of the app is the same, and stops them at the end. The part of the
phone is `ConnectTests/testARealMacFromTheFirstRun`.
"""
import os, pathlib, pty, re, select, shutil, subprocess, sys, tempfile, time

knode, cloud, simulator, shots, *extra = sys.argv[1:]
shots = pathlib.Path(shots)
ios = pathlib.Path(__file__).resolve().parent.parent
# Short: the path of a Unix socket has a limit.
root = pathlib.Path(tempfile.mkdtemp(prefix="kios", dir=os.environ.get("KNODE_TEST_ROOT", "/private/tmp")))
talk = root / "talk"
for folder in (root / "home", root / "bin", talk, shots):
    folder.mkdir(parents=True, exist_ok=True)
env = {
    "HOME": str(root / "home"), "USER": "tester", "TERM": "xterm", "PATH": f"{root}/bin:/usr/bin:/bin",
    "KNODE_HOME": str(root / "k"), "KNODE_SPACES_DIR": str(root / "home/Knode"),
    "CODEX_HOME": str(root / "codex"), "CLAUDE_CONFIG_DIR": str(root / "claude"),
    "XDG_CONFIG_HOME": str(root / "config"), "XDG_DATA_HOME": str(root / "data"),
    "KNODE_KEY_STORE": "file", "KNODE_EMBEDDINGS": "off", "KNODE_CLOUD_LOCAL": "1", "KNODE_CLOUD_BIN": cloud,
}


def run(*arguments):
    done = subprocess.run([knode, *arguments], env=env, capture_output=True, text=True, timeout=60, stdin=subprocess.DEVNULL)
    return done.stdout + done.stderr


def until(what, seconds, look):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if found := look():
            return found
        time.sleep(0.2)
    raise SystemExit(f"it did not happen in time: {what}")


said = ""
tests = connect = terminal = None
try:
    print(run("init", "work"))
    notes = root / "notes"
    notes.mkdir()
    (notes / "From the Mac.md").write_text("Written on the Mac.\n")
    print(run("import", str(notes)))
    print(run("service", "start"))
    connect, terminal = pty.fork()
    if connect == 0:
        os.execve(knode, [knode, "devices", "connect", "work", "--name", "Ada"], env)

    def listen():
        global said
        while select.select([terminal], [], [], 0)[0]:
            try:
                more = os.read(terminal, 65536)
            except OSError:
                more = b""
            if not more:
                break
            said += more.decode(errors="replace")

    def code():
        listen()
        return re.search(r"knode://pair#[A-Za-z0-9._-]+(?=\s)", said)

    until("the question of the first time", 30, lambda: listen() or "[y/N]" in said)
    os.write(terminal, b"y\n")
    link = until("the code", 60, code).group(0)
    environment = os.environ | {"TEST_RUNNER_KNODE_DEVICE_CODE": link, "TEST_RUNNER_KNODE_DEVICE_FOLDER": str(talk)}
    log = open(root / "xcodebuild.log", "w")
    tests = subprocess.Popen(
        ["xcodebuild", "-project", str(ios / "Knode.xcodeproj"), "-scheme", "Knode", "-destination", f"platform=iOS Simulator,id={simulator}",
         *extra, "test", "-only-testing:KnodeUITests/ConnectTests/testARealMacFromTheFirstRun"],
        env=environment, stdout=log, stderr=log)

    def number():
        listen()
        if tests.poll() is not None:
            raise SystemExit("the tests ended before the number: see " + log.name)
        return (talk / "number").exists() and (talk / "number").read_text()

    phone = until("the number on the phone", 600, number)
    listen()
    if phone not in re.sub(r"(?<=\d) (?=\d)", "", said.replace(link, "")):
        raise SystemExit(f"the numbers are not the same: {phone}")
    print("The same number on both.")
    os.write(terminal, b"y\n")
    until("the note of the phone on the Mac", 120, lambda: listen() or "From the phone" in run("search", "phone"))
    print("The note of the phone is on the Mac.")
    (talk / "seen").touch()
    failed = tests.wait(timeout=180)
    print(run("devices"))
    for picture in talk.glob("*.png"):
        shutil.copy(picture, shots)
    if failed:
        shutil.copy(log.name, shots / "xcodebuild.log")
        raise SystemExit(f"the tests of the phone failed: see {shots}/xcodebuild.log")
    print("Passed.")
finally:
    if tests and tests.poll() is None:
        tests.terminate()
        tests.wait()
    print(run("devices", "stop"), run("service", "stop"))
    if terminal:
        listen()
        (root / "terminal.log").write_text(said)
        os.close(terminal)
    if "KNODE_TEST_KEEP" not in os.environ:
        shutil.rmtree(root, ignore_errors=True)
