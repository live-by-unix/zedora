#!/usr/bin/env python3
"""Direct-upload deploy of website/ to Cloudflare Pages."""
import base64, hashlib, json, mimetypes, os, sys, urllib.request

API = "https://api.cloudflare.com/client/v4"
JWT = os.environ["PAGES_UPLOAD_JWT"]
ROOT = sys.argv[1] if len(sys.argv) > 1 else "website"
MANIFEST_OUT = sys.argv[2] if len(sys.argv) > 2 else "/tmp/pages_manifest.json"

def req(method, path, body=None):
    data = None
    headers = {"Authorization": f"Bearer {JWT}"}
    if body is not None:
        data = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    r = urllib.request.Request(API + path, data=data, headers=headers, method=method)
    with urllib.request.urlopen(r) as resp:
        return json.loads(resp.read())

files = {}  # path -> (hash, content)
for dirpath, _, names in os.walk(ROOT):
    for name in names:
        full = os.path.join(dirpath, name)
        rel = os.path.relpath(full, ROOT).replace(os.sep, "/")
        content = open(full, "rb").read()
        h = hashlib.md5(content).hexdigest()
        files[rel] = (h, content)

print(f"{len(files)} files")
hashes = [v[0] for v in files.values()]
missing = req("POST", "/pages/assets/check-missing", {"hashes": hashes})
missing_set = set(missing.get("result") or [])
print(f"{len(missing_set)} missing assets")

to_upload = [(rel, h, c) for rel, (h, c) in files.items() if h in missing_set]
BATCH = 20
for i in range(0, len(to_upload), BATCH):
    batch = to_upload[i:i+BATCH]
    payload = []
    for rel, h, c in batch:
        ct = mimetypes.guess_type(rel)[0] or "application/octet-stream"
        payload.append({
            "key": h,
            "value": base64.b64encode(c).decode(),
            "base64": True,
            "metadata": {"contentType": ct},
        })
    res = req("POST", "/pages/assets/upload", payload)
    if not res.get("success"):
        print("UPLOAD FAILED", res); sys.exit(1)
    print(f"uploaded batch {i//BATCH + 1} ({len(batch)} files)")

req("POST", "/pages/assets/upsert-hashes", {"hashes": hashes})
manifest = {"/" + rel: h for rel, (h, _) in files.items()}
with open(MANIFEST_OUT, "w") as f:
    json.dump(manifest, f)
print(f"manifest written: {MANIFEST_OUT} ({len(manifest)} entries)")
