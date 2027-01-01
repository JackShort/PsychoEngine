"""How an exported game closes, and what it does when the computer sleeps, a controller drops out, an error
ended it or it is started twice. Then where its window opens, and on a Mac what a screen reader gets.

It quits by its own command, asks before the window closes, and writes the saves that were asked for
before. On Windows it also closes when the player signs out. There all of it runs on a desktop that
nobody sees and with Windows' own renderer, so it needs no graphics card. LIFECYCLE_BACKEND=vulkan or
dx12 takes the card instead. LIFECYCLE_ONLY=closing,sleeping,unplugged,recovered,second,placed,read names
the parts to run.

On a Mac it also closes by Command+Q, by Quit in the Dock and when the player signs out. Another program
needs the user's consent to send those, so a small library in the game sends them to the game itself.
It also asks for the interface as a screen reader does, which needs the same consent.
Nothing reaches the program in front or the session.

Needs a player built by scripts/native.sh. DESKTOP_PROOF names a file for the report.
"""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "plugins"))
from engine_fixture import bell_yard, fixture
from desktop_player import PLAYER
WINDOWS = os.name == "nt"
MAC = sys.platform == "darwin"
if WINDOWS:
    import win32

# Reads what to send from QUIT_PLAN: a file to wait for and the way to quit, one of each a line. "read NAME ID" writes what
# a screen reader finds in the window to a file beside the one it waited for, and then presses an element.
QUITTER = r"""
#import <Cocoa/Cocoa.h>
static void walk(NSArray *all, NSMutableArray *out, NSString *wanted, id *found) {
  for (NSObject<NSAccessibility> *e in all) {
    if (![e respondsToSelector:@selector(accessibilityIdentifier)]) continue;
    NSRect at = e.accessibilityFrame;
    [out addObject:@[e.accessibilityIdentifier ?: @"", e.accessibilityRole ?: @"", e.accessibilityLabel ?: @"",
      @[@(at.origin.x), @(at.origin.y), @(at.size.width), @(at.size.height)]]];
    if ([e.accessibilityIdentifier isEqual:wanted]) *found = e;
    walk(e.accessibilityChildren, out, wanted, found);
  }
}
static void reads(NSString *folder, NSString *name, NSString *wanted) {
  NSMutableArray *out = [NSMutableArray new];
  id found = nil;
  for (NSWindow *window in NSApp.windows) walk(window.accessibilityChildren, out, wanted, &found);
  NSData *json = [NSJSONSerialization dataWithJSONObject:out options:0 error:nil];
  [json writeToFile:[folder stringByAppendingPathComponent:name] atomically:YES];
  [found accessibilityPerformPress];
}
static void quit(NSString *how) {
  if ([how isEqual:@"key"]) {
    [NSApp postEvent:[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint modifierFlags:NSEventModifierFlagCommand
      timestamp:NSProcessInfo.processInfo.systemUptime windowNumber:0 context:nil characters:@"q" charactersIgnoringModifiers:@"q"
      isARepeat:NO keyCode:12] atStart:NO];
    return;
  }
  NSAppleEventDescriptor *event = [NSAppleEventDescriptor appleEventWithEventClass:kCoreEventClass eventID:kAEQuitApplication
    targetDescriptor:NSAppleEventDescriptor.currentProcessDescriptor returnID:kAutoGenerateReturnID transactionID:kAnyTransactionID];
  if ([how isEqual:@"session"])
    [event setAttributeDescriptor:[NSAppleEventDescriptor descriptorWithEnumCode:kAEReallyLogOut] forKeyword:kAEQuitReason];
  [event sendEventWithOptions:NSAppleEventSendNoReply timeout:1 error:nil];
}
__attribute__((constructor)) static void start(void) {
  NSMutableArray *plan = [[NSProcessInfo.processInfo.environment[@"QUIT_PLAN"] componentsSeparatedByString:@"\n"] mutableCopy];
  [NSTimer scheduledTimerWithTimeInterval:0.05 repeats:YES block:^(NSTimer *timer) {
    if (plan.count < 2) return [timer invalidate];
    if (![NSFileManager.defaultManager fileExistsAtPath:plan[0]]) return;
    NSString *how = plan[1], *folder = [plan[0] stringByDeletingLastPathComponent];
    [plan removeObjectsInRange:NSMakeRange(0, 2)];
    NSArray *words = [how componentsSeparatedByString:@" "];
    if ([words[0] isEqual:@"read"]) return reads(folder, words[1], words[2]);
    quit(how);
  }];
}
"""
# A menu with an entry to quit, and a question before the window closes.
UI = """function view(u){
  const quit=u.game.quit
  if(quit.requested&&u.game.phase!=="menu"){
    command("quit",{hold:true})
    return <screen><dialog id="ask" aria-label="Quit?">
      <button id="stay" autofocus onPress="stay">Stay</button>
      <button id="save" onPress="save">Save and quit</button>
      <button id="leave" onPress="leave">Quit</button>
    </dialog></screen>
  }
  if(u.game.phase==="playing")return <screen><text id="score">{"Tick "+u.game.tick}</text></screen>
  return <screen id="menu">
    <button id="begin" autofocus onPress="begin">Start</button>
    {u.game.hasSave&&<button id="continue" onPress="load">{"Continue at "+u.game.lastSaved}</button>}
    {u.game.recovery&&<text id="kept">{u.game.recovery.tick+" "+u.game.recovery.continues}</text>}
    {quit.supported&&<button id="exit" onPress="leave">Quit</button>}
  </screen>
}
function handle(e){
  if(e.action==="begin")command("start")
  if(e.action==="load")command("load")
  if(e.action==="stay")command("quit",{cancel:true})
  if(e.action==="save")command("save")
  if(e.action==="save"||e.action==="leave")command("quit")
}
"""
PLAY = [{"wait": {"node": "begin"}}, {"press": "begin"}, {"wait": {"phase": "playing", "tick": 20}, "within": 400}]
# The game has to be gone long before a script comes to this step's end.
STAY = {"wait": {"ms": 100000}}


class Game:
    def __init__(self, exe, folder):
        self.exe, self.folder, self.data, self.runs = exe, folder, folder/"data", 0

    def run(self, steps, plan=(), keep=False, code=0, size=("--size", "320x180")):
        """Play a script, and on Windows and a Mac send messages meanwhile. Returns its folder, the answers and the seconds after the last file.
        The runs share a folder for the compiled shaders. What the player keeps in it goes first, unless `keep` is set."""
        self.runs += 1
        work = self.folder/f"run-{self.runs}"
        work.mkdir()
        if not keep:
            shutil.rmtree(self.data/"storage", ignore_errors=True)
        (work/"script.json").write_text(json.dumps(steps))
        command = [self.exe, *size, "--profile", "mobile", "--audio", "null", "--data", self.data, "--script", work/"script.json"]
        if WINDOWS:
            plan = [dict(step, until=str(work/step["until"])) for step in plan]
            got = win32.apart("driven", 600, json.dumps(plan), *command, timeout=630)
        else:
            env = dict(os.environ)
            quits = [f"{work/step['until']}\n{step['quit']}" for step in plan if "quit" in step]
            if quits:
                env.update(DYLD_INSERT_LIBRARIES=str(self.quitter()), QUIT_PLAN="\n".join(quits))
            got = dict(answers=[], code=subprocess.run(list(map(str, command)), env=env, timeout=300).returncode)
        why = self.data/"last-error.txt"
        assert got["code"] == code, (steps, got, why.read_text() if why.exists() else "")
        files = [f.stat().st_mtime for f in work.glob("*.json")]
        return work, got["answers"], time.time()-max(files)

    def quitter(self):
        library = self.folder/"quitter.dylib"
        if not library.exists():
            source = self.folder/"quitter.m"
            source.write_text(QUITTER)
            subprocess.run(["cc", "-dynamiclib", "-fobjc-arc", "-framework", "Cocoa", str(source), "-o", str(library)], check=True)
        return library


def saves(game):
    """The tick of each slot on the disk."""
    slots = {}
    for file in (game.data/"storage").glob("*.save-v1.*.json"):
        packet = json.loads(file.read_text())
        # Two marks beside them hold only the number of a save.
        if isinstance(packet, dict) and "record" in packet:
            slot = file.name.removesuffix(".json").rsplit(".", 1)[1]
            slots[slot] = max(slots.get(slot, 0), packet["tick"])
    return slots


def saved_soon(game, asked):
    """Only the slot `last` is there. The thread that plays finishes the ticks it has begun before it hands over the game."""
    kept, at = saves(game), json.loads(asked.read_text())["tick"]
    return set(kept) == {"last"} and 0 <= kept["last"]-at < 12


def platform(name, **data):
    return {"command": {"kind": "platform", "name": name, "data": data}}


def closing(game):
    out = {}
    # A menu's own entry, in the ordinary way through the interface.
    _, _, out["menu"] = game.run([{"wait": {"node": "exit"}}, {"inspect": "at.json"}, {"press": "exit"}, STAY])
    # A save and the end asked for between the same two frames.
    work, _, out["command"] = game.run([*PLAY, {"record": "at.json"}, platform("save", slot="last"), platform("quit"), STAY])
    assert saved_soon(game, work/"at.json"), saves(game)
    # The menu asks no question, so the window closes at once.
    _, _, out["unasked"] = game.run([{"wait": {"node": "exit"}}, {"inspect": "at.json"}, {"close": True}, STAY])
    # Stay, then save and quit.
    work, _, out["asked"] = game.run([
        *PLAY, {"close": True}, {"wait": {"node": "stay"}}, {"press": "stay"}, {"wait": {"frames": 5}}, {"inspect": "stayed.json"},
        {"close": True}, {"wait": {"node": "save"}}, {"wait": {"ms": 1500}}, {"record": "at.json"}, {"press": "save"}, STAY])
    assert not any(n["id"] == "ask" for n in json.loads((work/"stayed.json").read_text())["ui"]["semantics"])
    # The game goes on until the button is let go.
    assert 0 <= saves(game)["local"]-json.loads((work/"at.json").read_text())["tick"] < 60, saves(game)
    # Nobody answers the question. A second request closes the window.
    _, _, out["twice"] = game.run([*PLAY, {"close": True}, {"wait": {"node": "stay"}}, {"inspect": "at.json"}, {"close": True}, STAY])
    if WINDOWS:
        # The same through the window's own messages. The first one is only a question.
        asked = [*PLAY, {"inspect": "at.json"}, {"wait": {"node": "stay"}}, {"inspect": "asked.json"}, STAY]
        _, _, out["window"] = game.run(asked, [dict(until="at.json", close=True), dict(until="asked.json", close=True)])
        # Signing out: a query that is called off, then one that is not. The game does not ask back.
        query, end = 0x11, 0x16
        _, answers, out["session"] = game.run([*PLAY, {"inspect": "at.json"}, {"wait": {"ms": 1000}}, {"inspect": "later.json"}, STAY], [
            dict(until="at.json", ask=[[query, 0, 0], [end, 0, 0]]), dict(until="later.json", ask=[[query, 0, 0], [end, 1, 0]])])
        assert answers == [1, 0, 1, 0], answers
    if MAC:
        # In the menu Command+Q closes at once.
        _, _, out["key"] = game.run([{"wait": {"node": "exit"}}, {"inspect": "at.json"}, STAY], [dict(until="at.json", quit="key")])
        # In play it asks like the window's button, and so does the Dock. A second request closes.
        asked = [*PLAY, {"inspect": "at.json"}, {"wait": {"node": "stay"}}, {"inspect": "asked.json"}, STAY]
        for way in ("key", "dock"):
            work, _, out[way+" twice"] = game.run(asked, [dict(until="at.json", quit=way), dict(until="asked.json", quit=way)])
            assert (work/"asked.json").exists(), way
        # The question stays until it is answered, and the answer is followed.
        work, _, out["key saved"] = game.run([
            *PLAY, {"inspect": "at.json"}, {"wait": {"node": "save"}}, {"wait": {"ms": 1500}}, {"record": "asked.json"}, {"press": "save"}, STAY],
            [dict(until="at.json", quit="key")])
        assert 0 <= saves(game)["local"]-json.loads((work/"asked.json").read_text())["tick"] < 60, saves(game)
        # Signing out does not ask, and keeps what was saved before.
        work, _, out["session"] = game.run([*PLAY, {"record": "at.json"}, platform("save", slot="last"), {"inspect": "saved.json"}, {"wait": {"node": "stay"}}, {"inspect": "asked.json"}, STAY],
            [dict(until="saved.json", quit="session")])
        assert not (work/"asked.json").exists() and saved_soon(game, work/"at.json"), saves(game)
    # Also where the driver still compiles shaders behind the menu.
    assert max(out.values()) < 15, out
    return {k: round(v, 1) for k, v in out.items()}


def sleeping(game):
    """The computer sleeps during play, and the display stays on for a controller."""
    read = lambda work, name: json.loads((work/name).read_text())
    slept = [] if WINDOWS else [{"sleep": True}]
    work, _, _ = game.run([
        {"wait": {"node": "begin"}}, {"inspect": "menu.json"},
        {"pad": {"buttons": [0, 0, 0, 1], "axes": [0, 0, 0, 0]}}, {"wait": {"frames": 2}}, {"pad": None}, {"inspect": "pad.json"},
        *PLAY[1:], {"inspect": "play.json"}, *slept, {"wait": {"phase": "paused"}}, {"wait": {"frames": 3}}, {"inspect": "paused.json"},
        {"wait": {"ms": 3000}}, platform("resume"), {"wait": {"frames": 1}}, {"inspect": "again.json"}, {"exit": True}],
        # Suspend, and the message after waking.
        [dict(until="play.json", ask=[[0x218, 4, 0], [0x218, 0x12, 0]])])
    menu, pad, play, paused, again = (read(work, n+".json") for n in ("menu", "pad", "play", "paused", "again"))
    kept = [s["display"]["keptOn"] for s in (menu, pad, play, paused)]
    assert [k["now"] for k in kept[:3]] == [False, True, True] and kept[0]["times"] == 0 and kept[1]["times"] == 1, kept
    assert paused["phase"] == "paused" and any(d["kind"] == "sleep" for d in paused["input"]["devices"]), paused["input"]["devices"]
    # The game takes up at the tick where it stopped. A frame may hold a fifth of a second.
    assert again["phase"] == "playing" and 0 <= again["tick"]-paused["tick"] <= 24, (paused["tick"], again["tick"])
    return dict(paused=paused["tick"], again=again["tick"], kept=kept)


def unplugged(game):
    """The game waits when the controller in use is gone, and not for one that only lay there."""
    pad = lambda button=0: {"pad": {"buttons": [0, 0, 0, button], "axes": [0, 0, 0, 0]}}
    frames = {"wait": {"frames": 2}}
    work, _, _ = game.run([
        *PLAY, pad(), frames, {"key": "KeyW", "down": True}, frames, {"key": "KeyW", "down": False}, {"pad": None}, frames, {"inspect": "idle.json"},
        pad(), frames, pad(1), frames, pad(), frames, {"pad": None}, frames, {"inspect": "used.json"},
        pad(), platform("resume"), frames, {"inspect": "again.json"}, {"exit": True}])
    phases = [json.loads((work/n).read_text())["phase"] for n in ("idle.json", "used.json", "again.json")]
    assert phases == ["playing", "paused", "playing"], phases
    return phases


def nodes(file):
    return {n["id"]: n["name"] for n in json.loads(file.read_text())["ui"]["semantics"]}


def recovered(game):
    """After an error Continue goes on where the game stopped, once, and then from the player's own save."""
    menu = [{"wait": {"node": "begin"}}, {"inspect": "menu.json"}]
    fails = {"wait": {"tick": 10**9}, "within": 2}
    onward = [*menu, {"press": "continue"}, {"wait": {"phase": "playing"}, "within": 400}, {"wait": {"frames": 2}}, {"inspect": "on.json"}]
    game.run([*PLAY, platform("save"), {"wait": {"frames": 30}}, fails], code=1)
    kept = saves(game)
    assert kept["recovery"] > kept["local"], kept
    work, _, _ = game.run([*onward, fails], keep=True, code=1)
    first = nodes(work/"menu.json")
    assert first["continue"] == f"Continue at {kept['recovery']}" and first["kept"] == f"{kept['recovery']} true", first
    assert json.loads((work/"on.json").read_text())["tick"] >= kept["recovery"]
    # It failed again at once.
    work, _, _ = game.run([*onward, {"exit": True}], keep=True)
    again = nodes(work/"menu.json")
    assert again["continue"] == f"Continue at {kept['local']}" and "kept" not in again, again
    # Somebody ends the program, or it crashes. Nothing asks the game for its state then.
    journal = lambda: list((game.data/"storage").glob("*.journal.jsonl"))
    assert not journal()
    ends = [{"wait": {"ms": 2500}}, {"inspect": "at.json"}, {"kill": True}]
    work, _, _ = game.run([*PLAY, platform("save"), *ends], code=9)
    saved, at = saves(game)["local"], json.loads((work/"at.json").read_text())["tick"]
    assert journal() and at > saved, (saved, at)
    work, _, _ = game.run([*onward, *ends], keep=True, code=9)
    first, on = nodes(work/"menu.json"), json.loads((work/"on.json").read_text())["tick"]
    kept["killed"] = saves(game)["recovery"]
    assert at-90 <= kept["killed"] <= at+60 and kept["killed"] > saved, (kept, at)
    assert first["continue"] == f"Continue at {kept['killed']}" and on >= kept["killed"], (first, on)
    # It ended within a minute again. A game that is closed in order leaves nothing.
    work, _, _ = game.run([*menu, {"press": "begin"}, {"wait": {"phase": "playing", "tick": 90}, "within": 400}, {"exit": True}], keep=True)
    again = nodes(work/"menu.json")
    assert again["continue"] == f"Continue at {saved}" and "kept" not in again and not journal(), (again, journal())
    return kept


def generations(game):
    """A torn local save falls back on relaunch. Its repair keeps the intact generation."""
    game.run([*PLAY, platform("save"), {"wait": {"frames": 25}}, platform("save"),
              {"wait": {"frames": 2}}, {"exit": True}])
    head, = (game.data/"storage").glob("*.save-v1.*.head.local.json")
    pointer = json.loads(head.read_bytes())
    assert pointer["generation"] == 2, pointer
    def generation(index):
        return head.with_name(head.name.replace(".head.local.json", f".{index}.local.json"))
    before, damaged = generation(1-pointer["index"]), generation(pointer["index"])
    good = before.read_bytes()
    earlier, latest = (json.loads(f.read_bytes())["tick"] for f in (before, damaged))
    assert 0 < earlier < latest
    damaged.write_bytes(damaged.read_bytes()[:24])
    menu = [{"wait": {"node": "continue"}}, {"inspect": "menu.json"}]
    work, _, _ = game.run([*menu, {"press": "continue"}, {"wait": {"phase": "playing"}, "within": 400},
                           {"record": "continued.json"}, {"wait": {"frames": 6}}, platform("save"),
                           {"wait": {"frames": 2}}, {"exit": True}], keep=True)
    assert nodes(work/"menu.json")["continue"] == f"Continue at {earlier}"
    continued = json.loads((work/"continued.json").read_bytes())["tick"]
    assert earlier <= continued <= earlier+24, (earlier, continued)
    assert before.read_bytes() == good
    repaired = json.loads(damaged.read_bytes())
    new_head = json.loads(head.read_bytes())
    assert new_head["generation"] == 3 and new_head["index"] == pointer["index"]
    assert repaired["tick"] >= continued and repaired["hash"] == new_head["hash"]
    work, _, _ = game.run([*menu, {"exit": True}], keep=True)
    assert nodes(work/"menu.json")["continue"] == f"Continue at {repaired['tick']}"
    return dict(previous=earlier, damaged=latest, continued=continued, repaired=repaired["tick"])


def second(game):
    """The game is started again while it runs."""
    with ThreadPoolExecutor() as pool:
        first = pool.submit(game.run, [{"wait": {"node": "begin"}}, {"inspect": "at.json"}, {"wait": {"ms": 15000}}, {"inspect": "later.json"}, {"exit": True}])
        while not first.done() and not list(game.folder.glob(f"run-{game.runs}/at.json")):
            time.sleep(.1)
        work, _, seconds = game.run([{"wait": {"frames": 1}}, {"inspect": "never.json"}, {"exit": True}], keep=True)
        assert not (work/"never.json").exists() and seconds < 12, seconds
        later = json.loads((first.result()[0]/"later.json").read_text())
    assert [d["kind"] for d in later["input"]["devices"]].count("front") == 1, later["input"]["devices"]
    return round(seconds, 1)


def placed(game):
    """The project asks for a borderless window. The player chooses another mode, size and place, and finds them again."""
    kept = game.data/"storage/game.renderer.window.json"
    mode = game.data/"storage/game.renderer.windowMode.json"
    begin = {"wait": {"node": "begin"}, "within": 400}
    display = lambda work, name: json.loads((work/name).read_text())["display"]
    where = lambda d: (d["window"]["position"], d["window"]["size"])
    first = [begin, {"wait": {"windowMode": "borderless"}}, {"inspect": "first.json"}]
    work, _, _ = game.run([*first, {"exit": True}], size=())
    # Nobody chose that, so another version of the game may ask for something else.
    assert display(work, "first.json")["windowMode"] == "borderless" and not mode.exists()
    work, _, _ = game.run([*first, platform("windowMode", mode="windowed"), {"wait": {"windowMode": "windowed"}}, {"wait": {"ms": 500}}, {"inspect": "windowed.json"},
                           {"wait": {"ms": 2000}}, {"inspect": "moved.json"}, {"exit": True}],
                          [dict(until="windowed.json", place=[140, 90, 700, 500])] if WINDOWS else [], size=())
    left = display(work, "moved.json")
    if WINDOWS:
        assert left["window"]["position"] == [140, 90], left
    again = [begin, {"inspect": "again.json"}, {"exit": True}]
    work, _, _ = game.run(again, keep=True, size=())
    found = display(work, "again.json")
    assert found["windowMode"] == "windowed" and where(found) == where(left), (left, found)
    if sys.platform == "darwin":
        # Away from the middle. The place is that of the frame, not of what is in it.
        kept.write_text(json.dumps(dict(json.loads(kept.read_text()), at=[140, 90], size=[700, 500])))
        for _ in range(2):
            work, _, _ = game.run(again, keep=True, size=())
            moved = display(work, "again.json")
            assert where(moved) == ([140*moved["window"]["scaleFactor"], 90*moved["window"]["scaleFactor"]], [700*moved["window"]["scaleFactor"], 500*moved["window"]["scaleFactor"]]), moved
        kept.write_text(json.dumps(dict(json.loads(kept.read_text()), size=[v/moved["window"]["scaleFactor"] for v in where(left)[1]])))
    # The monitor is gone. The window keeps its size and opens on another one.
    def unplugged(**change):
        kept.write_text(json.dumps(dict(json.loads(kept.read_text()), monitor="gone", at=[90000, 90000], **change)))
        work, _, _ = game.run(again, keep=True, size=())
        return where(display(work, "again.json"))
    gone = unplugged()
    assert gone[1] == where(left)[1] and max(map(abs, gone[0])) < 20000, gone
    # It was a far larger one. The window is cut to what is there, and not again at the next start.
    huge = unplugged(size=[9000, 7000])
    work, _, _ = game.run(again, keep=True, size=())
    assert where(display(work, "again.json")) == huge, (huge, display(work, "again.json"))
    if WINDOWS:
        left_edge, top, right, bottom = win32.free()
        (x, y), (width, height) = huge
        title = 30*found["window"]["scaleFactor"]
        assert left_edge <= x and top <= y and x+width <= right+16 and y+title+height <= bottom, (huge, win32.free())
    return dict(left=where(left), found=where(found), gone=gone, huge=huge)


def read(game):
    """A screen reader finds the menu in the window, starts the game with it, and reads on during play."""
    if not MAC:
        return "only on a Mac. Windows desktop screen-reader coverage lives in targets/player-desktop/src/desktop_tests.blood"
    # The longer list comes with the frame after the first question.
    plan = [("at.json", "early.json", "-"), ("next.json", "menu.json", "begin"), ("play.json", "played.json", "-")]
    frames = {"wait": {"frames": 5}}
    work, _, _ = game.run([
        {"wait": {"node": "exit"}}, frames, {"inspect": "at.json"}, {"wait": {"ms": 500}}, {"inspect": "next.json"},
        {"wait": {"phase": "playing", "tick": 20}, "within": 400}, {"inspect": "play.json"}, {"wait": {"ms": 500}}, {"exit": True}],
        [dict(until=until, quit=f"read {name} {press}") for until, name, press in plan])
    menu, play = ({e[0]: e[1:] for e in json.loads((work/n).read_text())} for n in ("menu.json", "played.json"))
    shown = {n["id"]: n["bounds"] for n in json.loads((work/"next.json").read_text())["ui"]["semantics"]}
    assert menu["begin"][:2] == ["AXButton", "Start"] and menu["exit"][:2] == ["AXButton", "Quit"], menu
    # Points on the screen, upwards from below.
    (x, y, width, height), (left, low, *_) = menu["begin"][2], menu["exit"][2]
    assert abs(width-shown["begin"]["width"]) < 1 and abs(height-shown["begin"]["height"]) < 1, (menu, shown)
    assert abs((y+height)-(low+menu["exit"][2][3])-(shown["exit"]["y"]-shown["begin"]["y"])) < 1 and abs((left-x)-(shown["exit"]["x"]-shown["begin"]["x"])) < 1, (menu, shown)
    assert play["score"][0] == "AXStaticText" and "begin" not in play, play
    return dict(menu=len(menu), play=len(play))


if __name__ == "__main__":
    assert PLAYER.is_file(), "build the desktop player with scripts/native.sh"
    backend = os.environ.get("LIFECYCLE_BACKEND")
    if backend:
        os.environ["WGPU_BACKEND"] = backend
    elif WINDOWS:
        os.environ.update(WGPU_BACKEND="dx12", PSYCHOENGINE_SOFTWARE_GPU="1")
    with fixture("desktop-lifecycle") as (p, _):
        p.env["ENGINE_NATIVE_PLAYER"] = str(PLAYER)
        project = bell_yard(p.temp/"bell-yard")
        (project/"ui/game.jsx").write_text(UI)
        # Runs that name a size open a window all the same.
        (project/"ui/config.json").write_text(json.dumps(dict(version=1, presentation=dict(window=dict(mode="borderless")))))
        proc = subprocess.run([str(p.binary), "export", str(project), "--target", "native", "--output", "dist/native"], capture_output=True, text=True, encoding="utf-8", env=p.env, timeout=600)
        assert not proc.returncode, (proc.stdout, proc.stderr)
        game = Game(Path(json.loads(proc.stdout)["executable"]), p.temp)
        only = os.environ.get("LIFECYCLE_ONLY", "").split(",")
        checks = (closing, sleeping, unplugged, recovered, generations, second, placed, read)
        report = {check.__name__: check(game) for check in checks if only == [""] or check.__name__ in only}
    if "DESKTOP_PROOF" in os.environ:
        Path(os.environ["DESKTOP_PROOF"]).write_text(json.dumps(report, indent=2)+"\n", encoding="utf-8")
    print(json.dumps(report))
