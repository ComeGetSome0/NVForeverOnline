"""An agent's hands on one member of a running crew (crew.py), over the same bridge.

    python play.py NAME listen [seconds]        waits for new chat lines, then prints them and where everyone is
    python play.py NAME order "сядь"            an order to this member, as the boss says it
    python play.py NAME do CMD '{"args": ...}'  a bridge command (help lists them); "order сам" first keeps the crew's hands off
"""
import json, sys, time, tomllib
from pathlib import Path
from crew import Bridge, HERE


def brief(o):
    me, on = o["player"], o.get("online") or {}
    who = [f"{p['name']} {int(p['distance'])}" + (" crouching" if p["sneaking"] else "") + (" armed" if p["weapon_out"] else "") if p["here"] else f"{p['name']} elsewhere" for p in on.get("players", [])]
    return {"state": o["state"], "pos": me["pos"], "health": me["health"], "down": me["down"], "task": o["task"], "players": who}


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    name, what, *rest = sys.argv[1:]
    members = tomllib.loads((HERE / "crew.toml").read_text(encoding="utf-8"))
    i = [m["name"].lower() for m in members["member"]].index(name.lower())
    if what == "order":
        with open(HERE / members["member"][i].get("orders", "orders.txt"), "a", encoding="utf-8") as f:
            f.write(f"{members['member'][i]['name']} {rest[0]}\n")
        return
    b = Bridge(members.get("first-port", 7810) + i)
    if what == "do":
        print(json.dumps(b(rest[0], **json.loads(rest[1] if len(rest) > 1 else "{}")), ensure_ascii=False)[:6000])
        return
    # Lines heard since this member's last `listen`: the chat's lines have their own time.
    keep = HERE / "members" / members["member"][i]["name"] / "heard.json"
    seen = json.loads(keep.read_text()) if keep.exists() else []
    end = time.time() + float(rest[0] if rest else 50)
    while True:
        o = b("observe", radius=50, max=1)
        chat = o.get("chat") or []
        new = [c for c in chat if [round(c["at"], 1), c["from"], c["text"]] not in seen and c["from"].lower() != name.lower()]
        if new or time.time() > end:
            break
        time.sleep(0.4)
    keep.write_text(json.dumps([[round(c["at"], 1), c["from"], c["text"]] for c in chat]))
    for c in new:
        print(f"[{c['channel']}] {c['from']}: {c['text']}")
    print(json.dumps(brief(o), ensure_ascii=False))


if __name__ == "__main__":
    main()
