#!/usr/bin/env python3
"""Independent check of the 4.0 store migration: the 3.x Lance backup
against kludge.db, read by a reader kludge does not share.

Reads every `.lance` dataset under <lance dir> with pylance and every row
of <kludge.db> with Python's sqlite3 (+ sqlite-vec for the vec0 tables),
then compares: the table sets, every KV key and value (bytes), every
vector id, payload text and embedding (bit for bit), the dimensions, and
the full-text index row counts. A manifest (from the Rust stress fixture,
`build_stress_fixture`) is an optional third source. Exit 1 on any
difference.

After an upgrade, with the server stopped or not (both files are only
read):

    uv run --no-project --with pylance --with sqlite-vec --with pyarrow \
        python -I scripts/compare-lance-sqlite.py \
        ~/.kludge/lance.bak-<stamp> ~/.kludge/kludge.db

usage: compare-lance-sqlite.py <lance dir> <kludge.db> [manifest.json]
"""
import hashlib
import json
import os
import sqlite3
import struct
import sys

import lance
import pyarrow as pa
import sqlite_vec

SEP = "__sep__"


HASH = "sha256"


def h(b: bytes) -> str:
    if HASH == "fnv1a64":
        x = 0xCBF29CE484222325
        for c in b:
            x = ((x ^ c) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
        return f"{x:016x}"
    return hashlib.sha256(b).hexdigest()


def read_lance(root):
    kv, vec = {}, {}
    for name in sorted(os.listdir(root)):
        if not name.endswith(".lance"):
            continue
        tbl = name[: -len(".lance")].replace(SEP, "/")
        ds = lance.dataset(os.path.join(root, name))
        t = ds.to_table()
        cols = set(t.column_names)
        if {"id", "embedding", "payload_json"} <= cols:
            rows = {}
            dups = 0
            dim = None
            ft = t.schema.field("embedding").type
            if pa.types.is_fixed_size_list(ft):
                dim = ft.list_size
            for r in t.to_pylist():
                emb = r["embedding"]
                if r["id"] in rows:
                    dups += 1
                rows[r["id"]] = (r["payload_json"], struct.pack(f"<{len(emb)}f", *emb))
            vec[tbl] = {"dim": dim, "rows": rows, "n": t.num_rows, "dups": dups, "versions": ds.version}
        elif {"key", "value"} <= cols:
            rows = {}
            dups = 0
            for r in t.to_pylist():
                if r["key"] in rows:
                    dups += 1
                rows[r["key"]] = r["value"]
            kv[tbl] = {"rows": rows, "n": t.num_rows, "dups": dups, "versions": ds.version}
        else:
            print(f"?? {tbl}: unknown schema {t.schema}")
    return kv, vec


def read_sqlite(path):
    c = sqlite3.connect(path)
    c.enable_load_extension(True)
    sqlite_vec.load(c)
    c.enable_load_extension(False)
    kv = {}
    for (tbl,) in c.execute("SELECT tbl FROM kv_tables"):
        kv[tbl] = {}
    for tbl, k, v in c.execute("SELECT tbl, key, value FROM kv"):
        kv.setdefault(tbl, {})[bytes(k)] = bytes(v)
    vec = {}
    for tbl, dim, vt in c.execute("SELECT tbl, dim, vt FROM vec_dims"):
        rows = {}
        q = f'SELECT m.id, m.payload, v.embedding FROM vec_meta m JOIN "{vt}" v ON v.rowid = m.rid WHERE m.tbl = ?'
        for id_, payload, emb in c.execute(q, (tbl,)):
            rows[id_] = (payload, bytes(emb))
        n_meta = c.execute("SELECT count(*) FROM vec_meta WHERE tbl = ?", (tbl,)).fetchone()[0]
        n_vt = c.execute(f'SELECT count(*) FROM "{vt}"').fetchone()[0]
        vec[tbl] = {"dim": dim, "rows": rows, "n_meta": n_meta, "n_vt": n_vt}
    fts = {}
    for t in ("fts_notes", "fts_http_history"):
        fts[t] = c.execute(f"SELECT count(*) FROM {t}").fetchone()[0]
    meta = dict(c.execute("SELECT key, value FROM meta"))
    return kv, vec, fts, meta


def main():
    lroot, dbp = sys.argv[1], sys.argv[2]
    manifest = json.load(open(sys.argv[3])) if len(sys.argv) > 3 else None
    global HASH
    if manifest:
        HASH = manifest.get("hash", "sha256")
    lkv, lvec = read_lance(lroot)
    skv, svec, fts, meta = read_sqlite(dbp)
    bad = 0

    def fail(msg):
        nonlocal bad
        bad += 1
        print("FAIL", msg)

    print(f"lance: {len(lkv)} kv tables, {len(lvec)} vector tables")
    print(f"sqlite: {len(skv)} kv tables, {len(svec)} vector tables; meta={meta}")
    if set(lkv) != set(skv):
        fail(f"kv table sets differ: lance-only {set(lkv)-set(skv)}, sqlite-only {set(skv)-set(lkv)}")
    if set(lvec) != set(svec):
        fail(f"vector table sets differ: lance-only {set(lvec)-set(svec)}, sqlite-only {set(svec)-set(lvec)}")

    tot_rows = 0
    for t in sorted(lkv):
        L = lkv[t]
        S = skv.get(t, {})
        tot_rows += len(S)
        print(f"  kv {t}: lance {L['n']} rows ({L['dups']} dup keys, {L['versions']} versions) -> sqlite {len(S)} rows")
        if L["n"] - L["dups"] != len(S):
            fail(f"{t}: {L['n']-L['dups']} distinct keys in lance, {len(S)} rows in sqlite")
        for k, v in L["rows"].items():
            if k not in S:
                fail(f"{t}: key {k[:40]!r} missing in sqlite")
            elif S[k] != v:
                fail(f"{t}: key {k[:40]!r} value differs ({len(v)} vs {len(S[k])} bytes)")
        for k in S:
            if k not in L["rows"]:
                fail(f"{t}: key {k[:40]!r} in sqlite but not lance")
    tot_vec = 0
    for t in sorted(lvec):
        L = lvec[t]
        S = svec.get(t)
        if S is None:
            continue
        tot_vec += len(S["rows"])
        print(f"  vec {t}: lance {L['n']} rows dim {L['dim']} ({L['dups']} dup ids, {L['versions']} versions) -> sqlite {len(S['rows'])} rows dim {S['dim']} (meta {S['n_meta']}, vec0 {S['n_vt']})")
        if L["dim"] != S["dim"]:
            fail(f"{t}: dim {L['dim']} vs {S['dim']}")
        if L["n"] - L["dups"] != len(S["rows"]) or S["n_meta"] != S["n_vt"] or S["n_meta"] != len(S["rows"]):
            fail(f"{t}: counts lance {L['n']-L['dups']} sqlite rows {len(S['rows'])} meta {S['n_meta']} vec0 {S['n_vt']}")
        for id_, (p, e) in L["rows"].items():
            if id_ not in S["rows"]:
                fail(f"{t}: id {id_} missing in sqlite")
                continue
            sp, se = S["rows"][id_]
            if sp != p:
                fail(f"{t}: id {id_} payload differs")
            if se != e:
                fail(f"{t}: id {id_} embedding bytes differ")
        for id_ in S["rows"]:
            if id_ not in L["rows"]:
                fail(f"{t}: id {id_} in sqlite but not lance")
    # FTS counts: notes/items rows and http/history (+ history_body) keys.
    notes = len(svec.get("notes/items", {}).get("rows", {}))
    hist = set(skv.get("http/history", {})) | set(skv.get("http/history_body", {}))
    print(f"  fts: fts_notes {fts['fts_notes']} (notes {notes}), fts_http_history {fts['fts_http_history']} (history keys {len(hist)})")
    if fts["fts_notes"] != notes:
        fail("fts_notes count != notes/items rows")
    if fts["fts_http_history"] != len(hist):
        fail("fts_http_history count != http history keys")

    if manifest:
        print("manifest check:")
        for t, rows in manifest["kv"].items():
            S = skv.get(t)
            if S is None:
                fail(f"manifest kv table {t} missing in sqlite")
                continue
            if len(rows) != len(S):
                fail(f"manifest {t}: {len(rows)} rows expected, sqlite has {len(S)}")
            for kh, vh in rows.items():
                k = bytes.fromhex(kh)
                if k not in S:
                    fail(f"manifest {t}: key {kh[:40]} missing")
                elif h(S[k]) != vh:
                    fail(f"manifest {t}: key {kh[:40]} value hash differs")
            print(f"  kv {t}: {len(rows)} expected rows ok")
        for t, rows in manifest["vec"].items():
            S = svec.get(t)
            if S is None:
                fail(f"manifest vec table {t} missing in sqlite")
                continue
            if len(rows) != len(S["rows"]):
                fail(f"manifest {t}: {len(rows)} rows expected, sqlite has {len(S['rows'])}")
            for id_, (ph, eh) in rows.items():
                if id_ not in S["rows"]:
                    fail(f"manifest {t}: id {id_} missing")
                    continue
                sp, se = S["rows"][id_]
                if h(sp.encode()) != ph:
                    fail(f"manifest {t}: id {id_} payload hash differs")
                if h(se) != eh:
                    fail(f"manifest {t}: id {id_} embedding hash differs")
            print(f"  vec {t}: {len(rows)} expected rows ok")
        if set(manifest["kv"]) | set(manifest["vec"]) != set(skv) | set(svec):
            fail(f"manifest table set differs from sqlite: {set(manifest['kv'])|set(manifest['vec'])} vs {set(skv)|set(svec)}")

    print(f"TOTAL: {tot_rows} kv rows, {tot_vec} vectors compared; {bad} failure(s)")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
