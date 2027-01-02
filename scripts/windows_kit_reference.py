"""Pinned JS Kit 123d489, for windows_smoke.py reference mode only."""
import hashlib
import json
from pathlib import Path
import stat

from windows_smoke import is_link, plain_directory, require, write_artifact


MOD_SHA256 = "ef2621d41d3064111eb069dc2ccffc496cc67235f936cd0b25dfdf26cc3e6c07"
MARK = "test.kit.rendered"


def read(path):
    plain_directory(path.parent)
    info = path.lstat()
    require(not is_link(info) and stat.S_ISREG(info.st_mode), "Expected a plain Kit file")
    return path.read_bytes()


def files(root):
    plain_directory(root)
    for path in root.iterdir():
        info = path.lstat()
        require(not is_link(info), "Unexpected Kit link")
        if stat.S_ISDIR(info.st_mode):
            yield from files(path)
        else:
            yield path


def digest(root):
    result = hashlib.sha256()
    for path in sorted(files(root), key=lambda p: p.relative_to(root).as_posix()):
        data = read(path)
        if path.suffix not in (".ttf", ".webp"):
            data = data.replace(b"\r\n", b"\n")
        result.update(path.relative_to(root).as_posix().encode() + b"\0" + hashlib.sha256(data).digest())
    return result.hexdigest()


def node(root, name):
    pending = [root]
    while pending:
        item = pending.pop()
        if item["id"] == name:
            return item
        pending.extend(item.get("children", []))
    raise RuntimeError(f"Missing layout node: {name}")


def layout():
    # setup.rs::layout, fresh profile. Select chat immediately to measure a chat launch.
    root = json.loads(read(Path(__file__).resolve().parents[1] / "defaults/layouts/main.json"))

    def block(name, view):
        return dict(id=name, type="block", content={"mod": "kit", "props": {"view": view}})

    lists = node(root, "sidebar-lists")
    lists.clear()
    lists.update(block("list", "list"))
    node(root, "sidebar")["min"] = 220
    options = root["options"]
    options["sidebar_button"]["default"] = "hide"
    options["pane_gaps"]["default"] = "4"
    for key in ("space_marks", "helpers"):
        options.pop(key, None)
    for name, view in (("sidebar-top", "top"), ("sidebar-footer", "foot"), ("tabs", "bar"),
                       ("files", "files"), ("changes", "changes")):
        node(root, name)["content"] = block(name, view)["content"]
    node(root, "sidebar-footer")["size"] = {"px": 36}
    slots = [block("side-none", "side-none")]
    slots.extend(dict(id=f"side-{i}", type="block", content={"terminal": f"kit-side-{i}"})
                 for i in range(1, 13))
    node(root, "panel-body")["children"].append(dict(id="side", type="column", children=[
        dict(block("side-top", "side"), size={"px": 42}),
        dict(id="side-view", type="stack", active="side-none", terminal_padding=[6, 12], children=slots),
    ]))
    beside = dict(block("chat-beside", "chat"), hidden=True)
    beside["content"]["props"]["beside"] = True
    chat = dict(id="chat", type="row", corners={"radii": [11]*4, "outside": "chrome"},
                children=[block("chat-view", "chat"), beside])
    sheet = node(root, "sheet")["children"]
    main = node(root, "main")
    sheet[sheet.index(main)] = dict(id="center", type="stack", active="chat", children=[main, chat])
    root.pop("preview", None)
    root["link_handlers"] = ["kit"] + [x for x in root.get("link_handlers", []) if x != "kit"]
    return root


def prepare(env, source, engine):
    source, engine = source.absolute(), engine.absolute()
    require(engine.name == "herdr-kitd.exe", "Expected herdr-kitd.exe")
    home = Path(env["USERPROFILE"])
    profile = Path(env["HERDR_APP_HOME"])
    state = home / "kit-state"
    for path in (home, profile):
        plain_directory(path)
    state.mkdir()
    write_artifact(state / "lang", b"ru")
    env["HERDR_KIT_STATE"] = str(state)
    mod = profile / "mods/kit"
    mod.mkdir(parents=True)
    require(not mod.is_relative_to(source), "Kit source contains the scratch profile")
    for path in files(source):
        target = mod / path.relative_to(source)
        target.parent.mkdir(parents=True, exist_ok=True)
        write_artifact(target, read(path))
    require(digest(mod) == MOD_SHA256, "Expected unmodified JS Kit 123d489")

    def replace(name, before, after):
        path = mod / name
        text = path.read_text(encoding="utf8")
        require(text.count(before) == 1, f"Unexpected JS Kit source: {name}")
        path.write_text(text.replace(before, after), encoding="utf8")

    replace("platform.js", "nativeWindows = false", "nativeWindows = true")
    replace("locale.js", '"en"', '"ru"')
    # Never resolve an engine in another home, even if the window picked WSL.
    replace("engine.js", "export const BIN =", f"""
if (slash(home()) !== {json.dumps(home.as_posix())}) throw new Error("Wrong Kit home");
export const BIN =""")
    # A cached catalog from another view cannot confirm this socket's subscription.
    subscribe = 'this.call("sub", { topic }).then(d => {'
    replace("engine.js", subscribe, subscribe +
            ' if (topic === "catalog" && this.ws === ws) { this.catalogSocket = ws; cx.notify(); }')
    # Only the disposable copy emits the receipt, after Chat.render returned
    # and the local engine answered a subscription on the fresh connection.
    replace("main.js", "import { checking, props, run, theme }",
            "import { checking, props, run, theme, setShared as reportDraw }")
    replace("main.js", "    const side = SIDES[this.name];", f"""
    if (this.name === "chat" && !this.reported && store.chatShown() &&
        this.part.engine.ws && this.part.engine.catalogSocket === this.part.engine.ws) {{
      this.reported = true;
      reportDraw("{MARK}", {{session: {json.dumps(env["HC_SESSION"])}, at: Date.now()}});
    }}
    const side = SIDES[this.name];""")
    binary = home / ".local/bin/herdr-kitd.exe"
    binary.parent.mkdir(parents=True)
    data = read(engine)
    write_artifact(binary, data)
    (profile / "layouts").mkdir()
    write_artifact(profile / "layouts/kit.json", json.dumps(layout()).encode())
    write_artifact(profile / "shared.json", b'{"layout":"kit","frame.welcomed":true}')
    return hashlib.sha256(data).hexdigest()


def receipt(env):
    shared = json.loads(read(Path(env["HERDR_APP_HOME"]) / "shared.json"))
    mark = shared.get(MARK)
    if isinstance(mark, dict) and mark.get("session") == env["HC_SESSION"]:
        at = mark.get("at")
        if type(at) is int and at > 0:
            return at
    return None


def rendered(env, previous=None):
    try:
        current = receipt(env)
        daemon = json.loads(read(Path(env["HERDR_KIT_STATE"]) / "daemon.json"))
    except (FileNotFoundError, json.JSONDecodeError):
        return False
    return (current is not None and current != previous and
            all(type(daemon.get(k)) is int and daemon[k] > 0 for k in ("pid", "host")))
