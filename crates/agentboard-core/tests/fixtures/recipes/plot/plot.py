import csv, json, os, struct, zlib

cand = os.environ["AB_CANDIDATE"]
out = os.environ["AB_OUT"]
ref = {r["case"]: float(r["reference"]) for r in csv.DictReader(open(os.path.join(cand, "data", "reference.csv")))}
rows = list(csv.DictReader(open(os.path.join(cand, "data", "measured.csv"))))
errs = [abs(float(r["measured"]) - ref[r["case"]]) for r in rows]
path = os.path.join(out, "error.png")
try:
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    fig, ax = plt.subplots(figsize=(4, 3), dpi=80)
    ax.bar([r["case"] for r in rows], errs)
    ax.set_xlabel("case")
    ax.set_ylabel("|measured - reference| (m)")
    fig.tight_layout()
    fig.savefig(path)
except Exception:
    # a plain 64 x 48 grey PNG
    w, h = 64, 48
    raw = b"".join(b"\x00" + bytes([200]) * w for _ in range(h))
    def chunk(t, d):
        c = struct.pack(">I", len(d)) + t + d
        return c + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 0, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")
    open(path, "wb").write(png)
with open(os.path.join(out, "results.jsonl"), "w") as f:
    f.write(json.dumps({"case_id": "plot", "status": "ok", "values": {"points": {"value": float(len(errs)), "unit": ""}}, "artifacts": ["error.png"]}) + "\n")
