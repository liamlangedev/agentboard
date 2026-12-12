import csv, json, os, sys, time

params = json.load(open(os.environ["AB_PARAMS"]))
out = os.environ["AB_OUT"]
fault = params["fault"]
cand = os.environ["AB_CANDIDATE"]
ref = {r["case"]: float(r["reference"]) for r in csv.DictReader(open(os.path.join(cand, "data", "reference.csv")))}
meas = {r["case"]: float(r["measured"]) for r in csv.DictReader(open(os.path.join(cand, "data", "measured.csv")))}


def row(case):
    err = abs(meas[case] - ref[case]) * params["scale"]
    status = "ok" if err <= params["tolerance"] else "failed"
    return {"case_id": case, "status": status, "values": {"error": {"value": err, "unit": "m"}}}


res = open(os.path.join(out, "results.jsonl"), "w")


def emit(obj, raw=None):
    res.write((raw if raw is not None else json.dumps(obj)) + "\n")
    res.flush()


if fault == "forks":
    for _ in range(40):
        if os.fork() == 0:
            time.sleep(30)
            os._exit(0)
    time.sleep(30)
if fault == "memory":
    hog = b"x" * (900 * 1024 * 1024)
    time.sleep(30)

cases = ["c1", "c2", "c3", "c4", "c5", "c6"]
for c in cases:
    if fault == "missing" and c == "c3":
        continue
    if fault == "hang" and c == "c6":
        time.sleep(600)
    r = row(c)
    if fault == "wrong_id" and c == "c2":
        r["case_id"] = "zz9"
    if fault == "nan" and c == "c2":
        emit(r, raw=json.dumps(r).replace(json.dumps(r["values"]["error"]["value"]), "NaN"))
        continue
    if fault == "wrong_unit" and c == "c2":
        r["values"]["error"]["unit"] = "mm"
    if fault == "bad_status" and c == "c2":
        r["status"] = "passed"
    if fault == "extra_value" and c == "c2":
        r["values"]["bonus"] = {"value": 1.0, "unit": "m"}
    if fault == "path_escape" and c == "c2":
        r["artifacts"] = ["../../etc/passwd"]
    emit(r)
    if fault == "duplicate" and c == "c1":
        emit(r)
if fault == "garbage_line":
    emit(None, raw="this is not json")
if fault == "huge":
    with open(os.path.join(out, "big.bin"), "wb") as f:
        f.write(b"x" * (3 * 1024 * 1024))
res.close()
if fault == "exit1":
    sys.exit(1)
