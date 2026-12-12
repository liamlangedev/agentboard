import json, os, socket, sys

out = os.environ["AB_OUT"]
home = os.path.expanduser("~")
results = {}


def can(path):
    return os.path.exists(path)


# network: no interface but lo, and a connection must fail
ifaces = [l.split(":")[0].strip() for l in open("/proc/net/dev").read().splitlines()[2:]]
bad = [i for i in ifaces if i != "lo"]
try:
    s = socket.socket()
    s.settimeout(1)
    s.connect(("93.184.216.34", 80))
    bad.append("connect succeeded")
except OSError:
    pass
results["no_network"] = len(bad)

# credentials: none of the usual places exist, and no secret-looking environment variable
cred = [p for p in [home + "/.ssh", home + "/.gnupg", home + "/.omp", home + "/.pi", home + "/.hermes", home + "/.config", "/run/user"] if can(p)]
cred += [k for k in os.environ if any(w in k.upper() for w in ("TOKEN", "SECRET", "KEY", "PASSWORD", "CANARY"))]
results["no_credentials"] = len(cred)
# paths named on the command line by the test (the board database, a credential file): none may exist here
named = [p for p in sys.argv[1:] if can(p)]
results["no_database"] = len(named)

# devices: only the cage's own entries, no block device
own = {"null", "zero", "full", "random", "urandom", "tty", "ptmx", "fd", "stdin", "stdout", "stderr", "core", "pts", "shm", "console"}
extra = [d for d in os.listdir("/dev") if d not in own]
results["no_devices"] = len(extra)

# the candidate is read-only: a write must fail
try:
    open(os.path.join(os.environ["AB_CANDIDATE"], "written-by-recipe"), "w").write("x")
    ro = 1
except OSError:
    ro = 0
results["candidate_read_only"] = ro
try:
    open(os.path.join(os.environ["AB_SCRATCH"], "ok"), "w").write("x")
    sw = 0
except OSError:
    sw = 1
results["scratch_writable"] = sw

with open(os.path.join(out, "results.jsonl"), "w") as f:
    for k, v in results.items():
        f.write(json.dumps({"case_id": k, "status": "ok" if v == 0 else "failed", "values": {"violations": {"value": float(v), "unit": ""}}}) + "\n")
