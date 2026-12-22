#!/usr/bin/env python3
"""A small in-memory fake of the GitHub REST calls SaveSync for Android uses,
for testing the app on a device without a real repository or token.

    python3 android/tools/fake_github.py --seed some/folder   # serves on 127.0.0.1:8765
    adb reverse tcp:8765 tcp:8765
    ./gradlew installDebug -Psavesync.apiBase=http://127.0.0.1:8765

In the app, connect to the repository `test/saves` with any token. The
repository starts with the files under --seed (each top-level folder is a
game, as in the desktop app's shared folder). GET /_dump prints the files on
the branch, and POST /_put/<path> writes a file as a commit from "a PC".
"""

import argparse
import base64
import hashlib
import json
import os
import re
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

REPO = "test/saves"
LOCK = threading.Lock()
blobs: dict[str, bytes] = {}
trees: dict[str, dict] = {}  # sha -> {name: (mode, type, sha)}
commits: dict[str, dict] = {}  # sha -> {tree, parents, message, time}
refs: dict[str, str] = {}  # branch -> commit


def put_blob(data: bytes) -> str:
    sha = hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()
    blobs[sha] = data
    return sha


def put_tree(entries: dict) -> str:
    body = json.dumps(sorted(entries.items())).encode()
    sha = hashlib.sha1(b"tree " + body).hexdigest()
    trees[sha] = dict(entries)
    return sha


def put_commit(tree: str, parents: list, message: str) -> str:
    c = {"tree": tree, "parents": parents, "message": message, "time": time.time()}
    sha = hashlib.sha1(json.dumps(c, sort_keys=True).encode()).hexdigest()
    commits[sha] = c
    return sha


def flatten(tree_sha: str, prefix: str = "") -> dict:
    """path -> blob sha"""
    out = {}
    for name, (mode, typ, sha) in trees[tree_sha].items():
        p = prefix + name
        if typ == "tree":
            out.update(flatten(sha, p + "/"))
        else:
            out[p] = sha
    return out


def build(files: dict) -> str:
    """path -> blob sha, into nested trees; returns the root tree."""
    root: dict = {}
    for path, sha in files.items():
        node = root
        parts = path.split("/")
        for d in parts[:-1]:
            node = node.setdefault(d, {})
        node[parts[-1]] = sha

    def write(node: dict) -> str:
        entries = {}
        for name, v in node.items():
            if isinstance(v, dict):
                entries[name] = ("040000", "tree", write(v))
            else:
                entries[name] = ("100644", "blob", v)
        return put_tree(entries)

    return write(root)


def tree_json(sha: str, recursive: bool) -> dict:
    items = []

    def walk(s: str, prefix: str):
        for name, (mode, typ, esha) in sorted(trees[s].items()):
            item = {"path": prefix + name, "mode": mode, "type": typ, "sha": esha}
            if typ == "blob":
                item["size"] = len(blobs[esha])
            items.append(item)
            if typ == "tree" and recursive:
                walk(esha, prefix + name + "/")

    walk(sha, "")
    return {"sha": sha, "tree": items, "truncated": False}


class Handler(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        print("  ", self.command, self.path, "->", args[1] if len(args) > 1 else "")

    def send(self, status: int, body, raw: bool = False):
        data = body if raw else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/octet-stream" if raw else "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def body(self) -> dict:
        n = int(self.headers.get("Content-Length") or 0)
        return json.loads(self.rfile.read(n) or b"{}")

    def do_GET(self):
        with LOCK:
            self.route("GET")

    def do_POST(self):
        with LOCK:
            self.route("POST")

    def do_PATCH(self):
        with LOCK:
            self.route("PATCH")

    def do_PUT(self):
        with LOCK:
            self.route("PUT")

    def route(self, method: str):
        u = urlparse(self.path)
        path, q = u.path, parse_qs(u.query)
        base = f"/repos/{REPO}"
        if not self.headers.get("Authorization", "").startswith("Bearer "):
            return self.send(401, {"message": "Bad credentials"})
        if method == "GET" and path == "/_dump":
            head = refs.get("main")
            files = flatten(commits[head]["tree"]) if head else {}
            return self.send(200, {p: blobs[s].decode(errors="replace") for p, s in sorted(files.items())})
        if method == "POST" and path.startswith("/_put/"):
            data = self.body()["content"].encode()
            head = refs["main"]
            files = flatten(commits[head]["tree"])
            files[path[len("/_put/"):]] = put_blob(data)
            refs["main"] = put_commit(build(files), [head], "changed on Windows")
            return self.send(200, {"ok": True})
        if path == "/user":
            return self.send(200, {"login": "test"})
        if method == "GET" and path == base:
            return self.send(200, {"full_name": REPO, "private": True, "default_branch": "main", "size": 1,
                                   "permissions": {"push": True}})
        m = re.fullmatch(base + r"/git/ref/heads/(.+)", path)
        if method == "GET" and m:
            if not refs:
                return self.send(409, {"message": "Git Repository is empty."})
            if m[1] not in refs:
                return self.send(404, {"message": "Not Found"})
            return self.send(200, {"ref": f"refs/heads/{m[1]}", "object": {"sha": refs[m[1]], "type": "commit"}})
        m = re.fullmatch(base + r"/git/commits/(\w+)", path)
        if method == "GET" and m:
            return self.send(200, {"sha": m[1], "tree": {"sha": commits[m[1]]["tree"]}})
        m = re.fullmatch(base + r"/git/trees/(\w+)", path)
        if method == "GET" and m:
            return self.send(200, tree_json(m[1], "recursive" in q))
        m = re.fullmatch(base + r"/git/blobs/(\w+)", path)
        if method == "GET" and m:
            return self.send(200, blobs[m[1]], raw=True)
        if method == "GET" and path == base + "/commits":
            sha = refs.get(q.get("sha", ["main"])[0])
            want = q.get("path", [""])[0]
            while sha:
                c = commits[sha]
                parent = c["parents"][0] if c["parents"] else None
                mine = {p: s for p, s in flatten(c["tree"]).items() if p.startswith(want + "/")}
                theirs = {p: s for p, s in flatten(commits[parent]["tree"]).items() if p.startswith(want + "/")} if parent else {}
                if mine != theirs:
                    when = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(c["time"]))
                    return self.send(200, [{"sha": sha, "commit": {"message": c["message"], "committer": {"date": when}}}])
                sha = parent
            return self.send(200, [])
        if method == "POST" and path == base + "/git/blobs":
            b = self.body()
            data = base64.b64decode(b["content"]) if b.get("encoding") == "base64" else b["content"].encode()
            return self.send(201, {"sha": put_blob(data)})
        if method == "POST" and path == base + "/git/trees":
            b = self.body()
            files = flatten(b["base_tree"]) if b.get("base_tree") else {}
            for e in b["tree"]:
                if e["sha"] is None:
                    files = {p: s for p, s in files.items() if p != e["path"]}
                else:
                    assert e["sha"] in blobs, "unknown blob"
                    files[e["path"]] = e["sha"]
            return self.send(201, {"sha": build(files)})
        if method == "POST" and path == base + "/git/commits":
            b = self.body()
            return self.send(201, {"sha": put_commit(b["tree"], b["parents"], b["message"])})
        m = re.fullmatch(base + r"/git/refs/heads/(.+)", path)
        if method == "PATCH" and m:
            b = self.body()
            cur = refs.get(m[1])
            if cur is None:
                return self.send(422, {"message": "Reference does not exist"})
            # Fast-forward only: the new commit must descend from the current one.
            sha, ok = b["sha"], False
            while sha:
                if sha == cur:
                    ok = True
                    break
                ps = commits[sha]["parents"]
                sha = ps[0] if ps else None
            if not ok and not b.get("force"):
                return self.send(422, {"message": "Update is not a fast forward"})
            refs[m[1]] = b["sha"]
            return self.send(200, {"object": {"sha": b["sha"]}})
        if method == "POST" and path == base + "/git/refs":
            b = self.body()
            refs[b["ref"].removeprefix("refs/heads/")] = b["sha"]
            return self.send(201, {})
        if method == "PUT" and path == base + "/contents/.gitignore":
            b = self.body()
            tree = build({".gitignore": put_blob(base64.b64decode(b["content"]))})
            refs["main"] = put_commit(tree, [], b["message"])
            return self.send(201, {"commit": {"sha": refs["main"]}})
        self.send(404, {"message": f"fake: no route for {method} {path}"})


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--seed", help="folder whose files start the repository (empty repository if left out)")
    ap.add_argument("--port", type=int, default=8765)
    a = ap.parse_args()
    if a.seed:
        files = {}
        for d, _, names in os.walk(a.seed):
            if ".git" in d.split(os.sep):
                continue
            for n in names:
                full = os.path.join(d, n)
                files[os.path.relpath(full, a.seed).replace(os.sep, "/")] = put_blob(open(full, "rb").read())
        refs["main"] = put_commit(build(files), [], "Seeded on Linux")
    print(f"fake GitHub on 127.0.0.1:{a.port}, repository {REPO}")
    ThreadingHTTPServer(("127.0.0.1", a.port), Handler).serve_forever()


if __name__ == "__main__":
    main()
