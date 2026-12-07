"""Downloads package.json of the most downloaded Open VSX extensions into a folder.
Usage: python -I fetch_manifests.py <top.json> <out_dir> <count>"""
import json, sys, time, urllib.request, pathlib

top, out, count = sys.argv[1], pathlib.Path(sys.argv[2]), int(sys.argv[3])
out.mkdir(parents=True, exist_ok=True)
exts = json.load(open(top, encoding="utf-8"))["extensions"][:count]


def get(url):
    req = urllib.request.Request(url, headers={"User-Agent": "ember-code-compat-study"})
    with urllib.request.urlopen(req, timeout=30) as r:
        return r.read()


for e in exts:
    ns, name = e["namespace"], e["name"]
    dest = out / f"{ns}.{name}.json"
    if dest.exists():
        continue
    try:
        meta = json.loads(get(f"https://open-vsx.org/api/{ns}/{name}"))
        manifest_url = meta.get("files", {}).get("manifest")
        if not manifest_url:
            print("no manifest", ns, name)
            continue
        dest.write_bytes(get(manifest_url))
        print("ok", ns, name)
    except Exception as ex:  # keep going; report at the end
        print("fail", ns, name, ex)
    time.sleep(0.3)
