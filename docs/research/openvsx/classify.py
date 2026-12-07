"""Classifies downloaded VS Code extension manifests by what Ember would need to run them.
Usage: python -I classify.py <top.json> <manifests_dir> <out.json>"""
import json, sys, pathlib, collections

top, mdir, out = sys.argv[1], pathlib.Path(sys.argv[2]), sys.argv[3]
ranked = json.load(open(top, encoding="utf-8"))["extensions"]

rows = []
for rank, e in enumerate(ranked, 1):
    eid = f"{e['namespace']}.{e['name']}"
    path = mdir / f"{eid}.json"
    if not path.exists():
        continue
    try:
        m = json.loads(path.read_bytes().decode("utf-8-sig"))
    except Exception:
        continue
    c = m.get("contributes") or {}
    deps = {**(m.get("dependencies") or {}), **(m.get("devDependencies") or {})}
    has_code = bool(m.get("main") or m.get("browser"))
    pack = m.get("extensionPack") or []
    views = [v for vs in (c.get("views") or {}).values() for v in vs]
    webview_views = [v for v in views if v.get("type") == "webview"]
    tree_views = [v for v in views if v.get("type", "tree") == "tree"]
    lsp = any(k.startswith("vscode-languageclient") for k in deps)
    dap = bool(c.get("debuggers"))
    custom_ui = bool(webview_views or c.get("customEditors") or c.get("notebooks") or c.get("notebookRenderer"))
    declarative = sorted(k for k in c if k in (
        "themes", "iconThemes", "productIconThemes", "grammars", "snippets", "languages", "keybindings",
        "localizations", "jsonValidation", "semanticTokenScopes"))
    if pack and not has_code:
        kind = "pack"
    elif not has_code:
        kind = "declarative"
    elif custom_ui:
        kind = "custom-ui"
    elif lsp and dap:
        kind = "lsp+dap"
    elif lsp:
        kind = "lsp"
    elif dap:
        kind = "dap"
    else:
        kind = "api"
    rows.append({
        "rank": rank, "id": eid, "downloads": e.get("downloadCount"), "kind": kind,
        "has_code": has_code, "lsp_client": lsp, "debuggers": [d.get("type") for d in c.get("debuggers") or []],
        "webview_views": len(webview_views), "tree_views": len(tree_views),
        "custom_editors": len(c.get("customEditors") or []), "notebooks": len(c.get("notebooks") or []),
        "commands": len(c.get("commands") or []), "configuration": bool(c.get("configuration")),
        "declarative": declarative, "pack": pack, "engine": (m.get("engines") or {}).get("vscode"),
        "description": (e.get("description") or "")[:90],
    })
json.dump(rows, open(out, "w", encoding="utf-8"), indent=1)
counts = collections.Counter(r["kind"] for r in rows)
print(len(rows), dict(counts))
for r in rows:
    print(f"{r['rank']:>3} {r['kind']:<12} {r['id']:<50} dbg={','.join(r['debuggers'])} web={r['webview_views']} tree={r['tree_views']} ce={r['custom_editors']} nb={r['notebooks']} decl={','.join(r['declarative'])}")
