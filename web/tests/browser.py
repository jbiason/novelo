#!/usr/bin/env python3
"""Uses Novelo in Firefox, to test what needs a real browser.

    python3 web/tests/browser.py target/debug/novelo [FOLDER FOR SCREENSHOTS]

Firefox runs without a window and with a profile of its own, so it doesn't
matter if there is another one open. Set FIREFOX to the command to run it, if it
isn't `firefox`, and PROFILES to a folder it can use, if it can't use the
temporary one. For the one from Flathub:

    FIREFOX="flatpak run org.mozilla.firefox"
    PROFILES=~/.var/app/org.mozilla.firefox/cache
"""

import base64
import json
import os
import shlex
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_for(what, condition, seconds=10):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if result := condition():
            return result
        time.sleep(0.03)
    raise AssertionError(f"timed out waiting for {what}")


def connect(port):
    try:
        return socket.create_connection(("127.0.0.1", port), timeout=30)
    except OSError:
        return None


class Browser:
    """Firefox, through its Marionette protocol."""

    def __init__(self, dark=False):
        self.profile = tempfile.mkdtemp(prefix="novelo-test-", dir=os.environ.get("PROFILES"))
        port = free_port()
        preferences = {
            "marionette.port": port,
            "layout.css.prefers-color-scheme.content-override": 0 if dark else 1,
            "browser.shell.checkDefaultBrowser": False,
            "datareporting.policy.dataSubmissionEnabled": False,
            "toolkit.telemetry.reportingpolicy.firstRun": False,
            "app.update.enabled": False,
            "network.captive-portal-service.enabled": False,
            "network.connectivity-service.enabled": False,
            "dom.disable_beforeunload": False,
        }
        lines = [f"user_pref({json.dumps(k)}, {json.dumps(v)});" for k, v in preferences.items()]
        Path(self.profile, "user.js").write_text("\n".join(lines))
        command = shlex.split(os.environ.get("FIREFOX", "firefox"))
        self.process = subprocess.Popen(
            [*command, "--headless", "--no-remote", "--marionette", "--profile", self.profile],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True,
        )
        self.id = 0
        self.socket = wait_for("Firefox", lambda: connect(port), 60)
        self.receive()
        self.send("WebDriver:NewSession", {"capabilities": {"alwaysMatch": {
            "unhandledPromptBehavior": "ignore"}}})

    def receive(self):
        size = b""
        while not size.endswith(b":"):
            size += self.socket.recv(1)
        data = b""
        while len(data) < int(size[:-1]):
            data += self.socket.recv(int(size[:-1]) - len(data))
        return json.loads(data)

    def send(self, name, parameters=None):
        self.id += 1
        message = json.dumps([0, self.id, name, parameters or {}])
        self.socket.sendall(f"{len(message)}:{message}".encode())
        _, _, error, result = self.receive()
        if error:
            raise RuntimeError(f"{name}: {error['error']}: {error['message']}")
        return result.get("value") if isinstance(result, dict) else result

    def close(self):
        try:
            self.send("Marionette:Quit", {"flags": ["eForceQuit"]})
        except (OSError, RuntimeError, ValueError):
            pass
        try:
            self.process.wait(10)
        except subprocess.TimeoutExpired:
            os.killpg(self.process.pid, signal.SIGKILL)
        shutil.rmtree(self.profile, ignore_errors=True)

    def open(self, url):
        self.send("WebDriver:Navigate", {"url": url})

    def run(self, script, *arguments):
        return self.send("WebDriver:ExecuteScript", {"script": script, "args": arguments})

    def find(self, selector, text=None):
        """The first visible element, by its selector and text."""
        script = """return [...document.querySelectorAll(arguments[0])].find(e =>
            e.checkVisibility() && (!arguments[1] || e.textContent.trim() === arguments[1]))"""
        what = f"{selector} {text or ''}"
        return wait_for(what, lambda: self.run(script, selector, text))

    def click(self, selector, text=None):
        element = self.find(selector, text)
        self.run("arguments[0].scrollIntoView({block: 'center'})", element)
        self.send("WebDriver:ElementClick", {"id": next(iter(element.values()))})

    def type(self, selector, text):
        element = self.find(selector)
        self.send("WebDriver:ElementSendKeys", {"id": next(iter(element.values())), "text": text})

    def texts(self, selector):
        return self.run("""return [...document.querySelectorAll(arguments[0])]
            .map(e => e.textContent.trim())""", selector)

    def expect(self, selector, texts):
        try:
            wait_for(selector, lambda: self.texts(selector) == texts)
        except AssertionError:
            raise AssertionError(f"{selector}: {self.texts(selector)}, not {texts}") from None

    def screenshot(self, path):
        image = self.send("WebDriver:TakeScreenshot", {"full": True})
        path.write_bytes(base64.b64decode(image))


class Novelo:
    def __init__(self, program):
        self.program = program
        self.notes = Path(tempfile.mkdtemp(prefix="novelo-notes-"))
        self.port = free_port()
        self.url = f"http://localhost:{self.port}"
        self.start()

    def start(self):
        self.process = subprocess.Popen(
            [self.program, "--notes-dir", self.notes, "--listen", f"127.0.0.1:{self.port}"],
            stdout=subprocess.DEVNULL,
        )
        wait_for("Novelo", lambda: connect(self.port)).close()

    def stop(self):
        self.process.kill()
        self.process.wait()

    def close(self):
        self.stop()
        shutil.rmtree(self.notes)

    def file_with(self, text):
        return next(p for p in self.files() if text in p.read_text())

    def files(self):
        return [p for p in self.notes.rglob("*.md") if ".trash" not in p.parts]


def test(browser, novelo, screenshot):
    b = browser
    # Set once: if it is still there, nothing loaded a whole page.
    b.open(novelo.url)
    b.run("""const marks = document.documentElement.dataset;
        marks.samePage = "yes";
        document.addEventListener("securitypolicyviolation",
            (event) => marks.violation = event.violatedDirective)""")

    # The counter, which has to agree with the core.
    for example in json.loads((ROOT / "core/tests/lengths.json").read_text()):
        left = b.run("""const text = document.querySelector("textarea");
            text.value = arguments[0];
            text.dispatchEvent(new Event("input", {bubbles: true}));
            return document.querySelector(".counter").textContent""", example["text"])
        assert left == str(500 - example["length"]), (example, left)
    b.run("""const text = document.querySelector("textarea"); text.value = "x".repeat(501);
        text.dispatchEvent(new Event("input", {bubbles: true}))""")
    assert b.run("return document.querySelector('.new-note button').disabled")
    b.run("""const text = document.querySelector("textarea"); text.value = "";
        text.dispatchEvent(new Event("input", {bubbles: true}))""")

    # New notes. Enter goes from the title to the text, and doesn't save.
    enter = "\ue007"
    b.type(".new-note [name=title]", "First" + enter)
    assert b.run("return document.activeElement.name") == "text"
    b.type(".new-note textarea", "Another note")
    assert novelo.files() == []
    b.click(".new-note button", "Add")
    b.expect(".card .text", ["Another note"])
    b.expect(".card .title", ["First"])
    assert [p.name for p in novelo.files()] == ["First.md"]
    b.type(".new-note [name=title]", "Bikes/Looking for one")
    b.type(".new-note textarea", "Looking for a **motorbike** for long trips\nhttps://example.com/a")
    b.type(".new-note [name=tags]", "motorbike, trips")
    b.click(".new-note button", "Add")
    b.expect(".card strong", ["motorbike"])
    b.expect(".card .tag", ["#motorbike", "#trips"])
    b.expect(".card .title", ["Bikes/Looking for one", "First"])
    assert (novelo.notes / "Bikes/Looking for one.md").exists()
    assert b.run("return document.querySelector('.new-note textarea').value") == ""
    assert b.run("return document.querySelector('.new-note [name=title]').value") == ""

    # A title that is taken can be changed without writing the rest again.
    b.type(".new-note [name=title]", "First")
    b.type(".new-note textarea", "Added by keyboard")
    b.click(".new-note button", "Add")
    b.expect(".new-note .error", ["There is already a note called `First`."])
    assert b.run("return document.activeElement.name") == "title"
    b.run("document.querySelectorAll('.new-note :is(textarea, [name=title])')"
          ".forEach((field) => field.value = '')")

    # Ctrl+Enter also adds a note, but not one that is too long.
    ctrl_enter = "\ue009\ue007"
    b.type(".new-note [name=title]", "Keyboard")
    b.run("""const text = document.querySelector("textarea"); text.value = "x".repeat(501);
        text.dispatchEvent(new Event("input", {bubbles: true}))""")
    b.type(".new-note textarea", ctrl_enter)
    assert b.run("return document.querySelector('.new-note textarea').value") == "x" * 501
    b.run("""const text = document.querySelector("textarea"); text.value = "";
        text.dispatchEvent(new Event("input", {bubbles: true}))""")
    b.type(".new-note textarea", "Added by keyboard" + ctrl_enter)
    b.expect(".card:first-of-type .text", ["Added by keyboard"])
    assert len(novelo.files()) == 3
    b.click(".card:first-of-type .action", "Delete")
    b.click(".panel button", "Delete")
    b.expect(".card strong", ["motorbike"])
    wait_for("the note to be deleted", lambda: len(b.texts(".card")) == 2)

    # Followups, from the card and then inside the thread.
    b.click(".card:first-of-type .action", "+ Followup")
    b.find(".panel textarea")
    assert b.run("return document.activeElement.matches('.panel [name=title]')")
    b.type(".panel [name=title]", "Test ride")
    b.type(".panel textarea", "Test ride done")
    b.click(".panel button", "Add followup")
    b.expect(".highlight .text", ["Test ride done"])
    b.click(".highlight .action", "+ Followup")
    b.type(".panel [name=title]", "Smaller model")
    b.type(".panel textarea", "Ask about the smaller model")
    b.click(".panel button", "Add followup")
    b.expect(".indent-2 .text", ["Ask about the smaller model"])
    b.click(".thread .indent-0 .action", "+ Followup")
    b.type(".panel [name=title]", "Quotes")
    b.type(".panel textarea", "Asked for three quotes")
    b.click(".panel button", "Add followup")
    b.expect(".indent-1 .text", ["Test ride done", "Asked for three quotes"])
    titles = ["Bikes/Looking for one", "Test ride", "Smaller model", "Quotes"]
    b.expect(".thread:not(.card) .title", titles)
    assert len(list((novelo.notes / "Bikes").glob("*.md"))) == 4
    screenshot("thread")

    # Another title is another file, and another folder is for the whole thread.
    b.click(".indent-0 .action", "Edit")
    b.find(".panel")
    b.run("document.querySelector('.panel [name=title]').value = ''")
    b.type(".panel [name=title]", "Motor/Bikes/Looking" + ctrl_enter)
    titles = ["Motor/Bikes/Looking", "Test ride", "Smaller model", "Quotes"]
    b.expect(".thread:not(.card) .title", titles)
    b.expect(".panel", [])
    assert len(list((novelo.notes / "Motor/Bikes").glob("*.md"))) == 4

    # What isn't saved is only discarded if the user says so.
    b.click(".indent-2 .action", "+ Followup")
    b.type(".panel [name=title]", "only a title")
    b.click(".indent-0 .action", "Edit")
    b.send("WebDriver:DismissAlert")
    b.type(".panel textarea", "unsaved")
    b.click(".indent-0 .action", "Edit")
    b.send("WebDriver:DismissAlert")
    assert b.run("return document.querySelector('.panel textarea').value") == "unsaved"
    b.click(".indent-0 .action", "Edit")
    b.send("WebDriver:AcceptAlert")
    b.find(".indent-0 .panel textarea")
    b.click(".panel .action", "Cancel")
    wait_for("the form to close", lambda: not b.texts(".panel"))

    # Editing, with a change made elsewhere in the meantime.
    b.click(".indent-2 .action", "Edit")
    b.type(".panel textarea", " today")
    file = novelo.file_with("smaller model")
    file.write_text(file.read_text().replace("Ask about", "Asked about"))
    b.click(".panel button", "Save")
    b.expect(".indent-2 .text", ["Asked about the smaller model"])
    value = b.run("return document.querySelector('.panel textarea').value")
    assert "today" in value and value.startswith("Ask about"), value
    screenshot("conflict")
    b.click(".panel button", "Save")
    b.expect(".indent-2.highlight .text", [value])

    # Ctrl+Enter saves, from the text or the tags, when following up and editing.
    b.click(".indent-2 .action", "+ Followup")
    b.type(".panel [name=title]", "Keyboard")
    b.type(".panel textarea", "By keyboard" + ctrl_enter)
    b.expect(".indent-3.highlight .text", ["By keyboard"])
    b.click(".indent-3 .action", "Edit")
    b.type(".panel [name=tags]", "keys" + ctrl_enter)
    b.expect(".indent-3 .tag", ["#keys"])
    b.expect(".panel", [])
    b.click(".indent-3 .action", "Delete")
    b.click(".panel button", "Delete")
    b.expect(".indent-3", [])

    # Public and private.
    b.click(".indent-0 .action", "Make public")
    screenshot("publish")
    b.click(".panel button", "Make public")
    b.expect(".public", ["public"])
    b.click(".indent-0 button", "Make private")
    b.expect(".public", [])

    # The map, where everything stays in the map.
    b.click(".views a", "Map")
    boxes = ["Looking", "Test ride", "Smaller model", "Quotes"]
    b.expect(".box", boxes)
    b.expect(".selected strong", ["motorbike"])
    b.click(".box", "Test ride")
    b.expect(".box[aria-current]", ["Test ride"])
    b.expect(".selected .text", ["Test ride done"])
    assert b.run("return document.activeElement.textContent.trim()") == "Test ride"
    screenshot("map")
    b.click(".selected .action", "+ Followup")
    b.type(".panel [name=title]", "It's 'quoted'")
    b.type(".panel textarea", "From the map")
    b.click(".panel button", "Add followup")
    b.expect(".selected .text", ["From the map"])
    b.click(".selected .action", "Edit")
    b.type(".panel textarea", "!")
    b.click(".panel button", "Save")
    b.expect(".selected .text", ["From the map!"])

    # A map that doesn't fit stays where it was.
    b.send("WebDriver:SetWindowRect", {"width": 420, "height": 900})
    b.click(".box", "Quotes")
    b.expect(".selected .text", ["Asked for three quotes"])
    assert b.run("""const map = document.querySelector(".map").getBoundingClientRect();
        const box = document.querySelector(".box[aria-current]").getBoundingClientRect();
        return box.left >= map.left && box.right <= map.right""")
    left = b.run("return document.querySelector('.map').scrollLeft")
    assert left > 0
    b.click(".selected .action", "Edit")
    b.find(".panel")
    assert b.run("return document.querySelector('.map').scrollLeft") == left
    b.click(".panel .action", "Cancel")
    b.send("WebDriver:SetWindowRect", {"width": 1000, "height": 900})
    b.click(".box", "It's 'quoted'")
    b.expect(".selected .text", ["From the map!"])
    b.click(".selected .action", "Delete")
    b.click(".panel button", "Delete")
    b.expect(".selected .text", ["Test ride done"])
    b.expect(".box", boxes)
    b.click(".views a", "List")
    b.expect(".indent-1 .text", ["Test ride done", "Asked for three quotes"])

    # A deletion that is refused leaves the rest of the page alone.
    b.click(".indent-0 .action", "Delete")
    b.find(".panel")
    file = novelo.file_with("motorbike**")
    original = file.read_text()
    file.write_text(original.replace("Looking", "Still looking"))
    b.click(".panel button", "Delete")
    b.find(".panel .error")
    b.find(".new-note")
    b.expect(".card .text", ["Another note"])
    file.write_text(original)
    b.click(".panel button", "Delete")
    b.find(".panel .error")
    b.click(".panel .action", "Cancel")

    # Back to a card, which expands with a click anywhere.
    b.click(".views a", "Collapse")
    b.expect(".card .expand", ["3 followups"])
    b.click(".card .text strong")
    b.expect(".indent-1 .text", ["Test ride done", "Asked for three quotes"])

    # Deleting only a note, and then the top-level one.
    b.click(".indent-1 .action", "Delete")
    b.find(".panel")
    screenshot("delete")
    b.click(".panel button", "Delete")
    b.expect(".indent-1 .text", [value, "Asked for three quotes"])
    b.click(".indent-0 .action", "Delete")
    b.click(".panel button", "Delete")
    b.expect(".card .text", ["Asked for three quotes", value, "Another note"])
    marks = b.run("return {...document.documentElement.dataset}")
    assert marks == {"samePage": "yes"}, marks
    assert b.run("return location.pathname") == "/"

    # Tags, search and going back.
    b.click(".card .action", "Edit")
    b.type(".panel [name=tags]", "money")
    b.click(".panel button", "Save")
    b.find(".highlight .tag", "#money")
    b.open(novelo.url)
    b.run("""const tags = document.querySelector("select"); tags.value = "money";
        tags.dispatchEvent(new Event("change", {bubbles: true}))""")
    b.expect(".card .text", ["Asked for three quotes"])
    b.type("[type=search]", "ANOTHER\ue007")
    b.expect("mark", ["Another"])
    screenshot("search")
    b.click(".result .date")
    b.expect(".highlight .text", ["Another note"])

    # Deleting from the note's own page leaves its address.
    b.click(".action", "Delete")
    b.click(".panel button", "Delete")
    b.expect(".card .text", ["Asked for three quotes", value])
    assert b.run("return location.pathname") == "/"
    b.send("WebDriver:Back")
    b.find("main p", "There is nothing here. The note may have been deleted.")
    b.open(novelo.url)
    screenshot("timeline")

    # Without an answer, the text stays.
    b.click(".card .action", "+ Followup")
    b.type(".panel [name=title]", "Still")
    b.type(".panel textarea", "still here")
    novelo.stop()
    b.click(".panel button", "Add followup")
    b.find("#failure")
    assert b.run("return document.querySelector('.panel textarea').value") == "still here"
    novelo.start()
    b.click(".panel button", "Add followup")
    b.expect(".highlight .text", ["still here"])
    wait_for("the warning to go", lambda: b.run("return document.querySelector('#failure').hidden"))


def main():
    program = Path(sys.argv[1]).resolve()
    screenshots = Path(sys.argv[2]) if len(sys.argv) > 2 else None
    novelo = Novelo(program)
    browser = None

    def screenshot(name):
        if not screenshots:
            return
        for size, width in [("wide", 1000), ("narrow", 420)]:
            browser.send("WebDriver:SetWindowRect", {"width": width, "height": 900})
            browser.screenshot(screenshots / f"{name}-{size}.png")
        browser.send("WebDriver:SetWindowRect", {"width": 1000, "height": 900})

    try:
        browser = Browser(dark="DARK" in os.environ)
        browser.send("WebDriver:SetWindowRect", {"width": 1000, "height": 900})
        try:
            test(browser, novelo, screenshot)
        except BaseException:
            if screenshots:
                browser.screenshot(screenshots / "failure.png")
            raise
        print("Everything works in the browser.")
    finally:
        if browser:
            browser.close()
        novelo.close()


if __name__ == "__main__":
    main()
